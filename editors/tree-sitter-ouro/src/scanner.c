/*
 * External scanner for tree-sitter-ouro.
 *
 * Produces the tokens a context-free lexer can't:
 *
 * - NEWLINE, INDENT, DEDENT, Python-style, from a stack of indent widths.
 *   Blank lines and comment-only lines produce nothing. Inside brackets the
 *   grammar never asks for NEWLINE/INDENT/DEDENT, so line breaks there are
 *   plain whitespace (implicit line joining).
 * - The opening and closing quotes of strings and f-strings, and the literal
 *   runs between them. Strings end on the line they start, as in the
 *   compiler's lexer. In f-strings, `{{` and `}}` are literal text and a
 *   single `{` starts an interpolation (lexed by the grammar).
 *
 * The NEWLINE/INDENT/DEDENT tokens are zero-width and placed before the line
 * break, so the whitespace and comments after them are still lexed as
 * extras (comments keep their own nodes).
 */

#include "tree_sitter/alloc.h"
#include "tree_sitter/array.h"
#include "tree_sitter/parser.h"

#include <stdbool.h>
#include <stdint.h>
#include <string.h>

enum TokenType {
  NEWLINE,
  INDENT,
  DEDENT,
  STRING_START,
  FSTRING_START,
  STRING_CONTENT,
  STRING_END,
  DOCSTRING,
  QUOTE_START,
  QUOTE_STMT_START,
};

/* A string delimiter: the quote character, plus a flag for f-strings. */
#define DELIM_F 0x80
#define DELIM_QUOTE 0x7f

/* Tab width in indentation, as in the compiler's lexer (which reports tabs
 * as an error). */
#define TAB_WIDTH 4

typedef struct {
  Array(uint16_t) indents;
  Array(uint8_t) delimiters;
} Scanner;

static inline void advance(TSLexer *lexer) { lexer->advance(lexer, false); }

static inline void skip(TSLexer *lexer) { lexer->advance(lexer, true); }

/* Inside a string: a literal run, or the closing quote. */
static bool scan_string(Scanner *scanner, TSLexer *lexer, const bool *valid_symbols) {
  uint8_t delim = *array_back(&scanner->delimiters);
  int32_t quote = delim & DELIM_QUOTE;
  bool is_f = (delim & DELIM_F) != 0;
  bool has_content = false;

  for (;;) {
    int32_t c = lexer->lookahead;
    if (c == 0 || c == '\n' || c == '\r' || c == '\\') {
      // End of line or file: the string is unterminated (the grammar
      // reports a MISSING end). A backslash starts an escape sequence,
      // which the grammar lexes.
      break;
    }
    if (c == quote) {
      if (has_content || !valid_symbols[STRING_END]) {
        break;
      }
      advance(lexer);
      lexer->mark_end(lexer);
      (void)array_pop(&scanner->delimiters);
      lexer->result_symbol = STRING_END;
      return true;
    }
    if (is_f && (c == '{' || c == '}')) {
      advance(lexer);
      if (lexer->lookahead == c) {
        // `{{` or `}}`: a literal brace.
        advance(lexer);
        lexer->mark_end(lexer);
        has_content = true;
        continue;
      }
      // A single brace: an interpolation starts (or a stray `}`). The token
      // ends before it.
      break;
    }
    advance(lexer);
    lexer->mark_end(lexer);
    has_content = true;
  }

  if (has_content) {
    lexer->result_symbol = STRING_CONTENT;
    return true;
  }
  return false;
}

static bool scan_string_start(Scanner *scanner, TSLexer *lexer, const bool *valid_symbols) {
  bool is_f = false;
  if (lexer->lookahead == 'f' || lexer->lookahead == 'F') {
    is_f = true;
    advance(lexer);
  }
  int32_t quote = lexer->lookahead;
  if (quote != '"' && quote != '\'') {
    return false;
  }
  if (is_f ? !valid_symbols[FSTRING_START] : !valid_symbols[STRING_START]) {
    return false;
  }
  advance(lexer);
  lexer->mark_end(lexer);
  array_push(&scanner->delimiters, (uint8_t)(quote | (is_f ? DELIM_F : 0)));
  lexer->result_symbol = is_f ? FSTRING_START : STRING_START;
  return true;
}

/* A docstring: `"""`, then everything through the closing `"""`. */
static bool scan_docstring(TSLexer *lexer) {
  for (int i = 0; i < 3; i++) {
    if (lexer->lookahead != '"') {
      return false;
    }
    advance(lexer);
  }
  int quotes = 0;
  while (!lexer->eof(lexer)) {
    if (lexer->lookahead == '\\') {
      quotes = 0;
      advance(lexer);
      if (!lexer->eof(lexer)) {
        advance(lexer);
      }
    } else if (lexer->lookahead == '"') {
      advance(lexer);
      if (++quotes == 3) {
        lexer->mark_end(lexer);
        lexer->result_symbol = DOCSTRING;
        return true;
      }
    } else {
      quotes = 0;
      advance(lexer);
    }
  }
  return false;
}

/* A `=` outside brackets and strings before the end of the line: then
 * `quote: str = "hi"` at the start of a line is a binding, not a quote. */
static bool binds_on_line(TSLexer *lexer) {
  int depth = 0;
  int32_t prev = 0;
  while (!lexer->eof(lexer) && lexer->lookahead != '\n' && lexer->lookahead != '\r' &&
         lexer->lookahead != '#') {
    int32_t c = lexer->lookahead;
    if (c == '"' || c == '\'') {
      advance(lexer);
      while (!lexer->eof(lexer) && lexer->lookahead != c && lexer->lookahead != '\n') {
        if (lexer->lookahead == '\\') {
          advance(lexer);
        }
        advance(lexer);
      }
      advance(lexer);
      prev = c;
      continue;
    }
    advance(lexer);
    if (c == '(' || c == '[' || c == '{') {
      depth++;
    } else if ((c == ')' || c == ']' || c == '}') && depth > 0) {
      depth--;
    } else if (c == '=' && depth == 0 && lexer->lookahead != '=' && lexer->lookahead != '>' && prev != '=' &&
               prev != '!' && prev != '<' && prev != '>') {
      return true;
    }
    prev = c;
  }
  return false;
}

/* `quote name:` ending the line, after the word `quote` (already marked as
 * the token's end): the statement form of `name = quote:`. */
static bool scan_quote_stmt(TSLexer *lexer, const bool *valid_symbols) {
  if (!valid_symbols[QUOTE_STMT_START]) {
    return false;
  }
  int32_t c = lexer->lookahead;
  if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_')) {
    return false;
  }
  while ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_') {
    advance(lexer);
    c = lexer->lookahead;
  }
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
    advance(lexer);
  }
  if (lexer->lookahead != ':') {
    return false;
  }
  advance(lexer);
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
    advance(lexer);
  }
  if (!(lexer->lookahead == '\n' || lexer->lookahead == '\r' || lexer->lookahead == '#' || lexer->eof(lexer))) {
    return false;
  }
  lexer->result_symbol = QUOTE_STMT_START;
  return true;
}

/* `quote name:` at the start of a line, after the line break. */
static bool scan_quote_stmt_line(TSLexer *lexer, const bool *valid_symbols) {
  const char *word = "quote";
  for (const char *c = word; *c; c++) {
    if (lexer->lookahead != *c) {
      return false;
    }
    advance(lexer);
  }
  if (lexer->lookahead != ' ' && lexer->lookahead != '\t') {
    return false;
  }
  lexer->mark_end(lexer);
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
    advance(lexer);
  }
  return scan_quote_stmt(lexer, valid_symbols);
}

/* `quote:` and an expression on the line; in `if price > quote:` no token
 * is valid and `quote` is a name. */
static bool scan_quote(Scanner *scanner, TSLexer *lexer, const bool *valid_symbols) {
  uint32_t indent = scanner->indents.size > 0 ? *array_back(&scanner->indents) : 0;
  bool starts_line = lexer->get_column(lexer) <= indent;
  const char *word = "quote";
  for (const char *c = word; *c; c++) {
    if (lexer->lookahead != *c) {
      return false;
    }
    advance(lexer);
  }
  int32_t next = lexer->lookahead;
  if ((next >= 'a' && next <= 'z') || (next >= 'A' && next <= 'Z') ||
      (next >= '0' && next <= '9') || next == '_') {
    return false;
  }
  lexer->mark_end(lexer);
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
    advance(lexer);
  }
  if (lexer->lookahead != ':') {
    return scan_quote_stmt(lexer, valid_symbols);
  }
  advance(lexer);
  lexer->mark_end(lexer);
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t') {
    advance(lexer);
  }
  bool ends_line = lexer->lookahead == '\n' || lexer->lookahead == '\r' ||
                   lexer->lookahead == '#' || lexer->eof(lexer);
  if (!ends_line && valid_symbols[QUOTE_START] && !(starts_line && binds_on_line(lexer))) {
    lexer->result_symbol = QUOTE_START;
    return true;
  }
  return false;
}

bool tree_sitter_ouro_external_scanner_scan(void *payload, TSLexer *lexer,
                                            const bool *valid_symbols) {
  Scanner *scanner = (Scanner *)payload;

  // During error recovery every symbol is valid; these two never are at
  // once otherwise.
  bool error_recovery_mode = valid_symbols[STRING_CONTENT] && valid_symbols[INDENT];

  if (valid_symbols[STRING_CONTENT] && scanner->delimiters.size > 0 && !error_recovery_mode) {
    return scan_string(scanner, lexer, valid_symbols);
  }

  lexer->mark_end(lexer);

  bool found_end_of_line = false;
  uint32_t indent_length = 0;
  int32_t first_comment_indent_length = -1;
  for (;;) {
    if (lexer->lookahead == '\n') {
      found_end_of_line = true;
      indent_length = 0;
      skip(lexer);
    } else if (lexer->lookahead == ' ') {
      indent_length++;
      skip(lexer);
    } else if (lexer->lookahead == '\t') {
      indent_length += TAB_WIDTH;
      skip(lexer);
    } else if (lexer->lookahead == '\r' || lexer->lookahead == '\f') {
      skip(lexer);
    } else if (lexer->lookahead == '#') {
      // A comment after code on the same line: let the grammar lex it as
      // an extra; the line break after it is scanned on the next call.
      if (!found_end_of_line) {
        return false;
      }
      // A comment-only line produces no tokens, but a comment indented at
      // least as deep as the current block stays inside the block (see the
      // DEDENT condition below).
      if (first_comment_indent_length == -1) {
        first_comment_indent_length = (int32_t)indent_length;
      }
      while (lexer->lookahead && lexer->lookahead != '\n') {
        skip(lexer);
      }
    } else if (lexer->eof(lexer)) {
      indent_length = 0;
      found_end_of_line = true;
      break;
    } else {
      break;
    }
  }

  if (found_end_of_line) {
    if (scanner->indents.size > 0) {
      uint16_t current = *array_back(&scanner->indents);

      if (valid_symbols[INDENT] && indent_length > current) {
        array_push(&scanner->indents, (uint16_t)indent_length);
        lexer->result_symbol = INDENT;
        return true;
      }

      if (valid_symbols[DEDENT] && indent_length < current &&
          first_comment_indent_length < (int32_t)current) {
        (void)array_pop(&scanner->indents);
        lexer->result_symbol = DEDENT;
        return true;
      }
    }

    if (valid_symbols[NEWLINE] && !error_recovery_mode) {
      lexer->result_symbol = NEWLINE;
      return true;
    }
  }

  if (!error_recovery_mode && lexer->lookahead == 'q') {
    if (!found_end_of_line &&
        (valid_symbols[QUOTE_START] || valid_symbols[QUOTE_STMT_START])) {
      return scan_quote(scanner, lexer, valid_symbols);
    }
    if (found_end_of_line && valid_symbols[QUOTE_STMT_START]) {
      return scan_quote_stmt_line(lexer, valid_symbols);
    }
    // A continuation line inside brackets.
    if (found_end_of_line && valid_symbols[QUOTE_START]) {
      return scan_quote(scanner, lexer, valid_symbols);
    }
  }

  if (first_comment_indent_length == -1 && !error_recovery_mode && valid_symbols[DOCSTRING] &&
      lexer->lookahead == '"') {
    return scan_docstring(lexer);
  }

  if (first_comment_indent_length == -1 && !error_recovery_mode &&
      (valid_symbols[STRING_START] || valid_symbols[FSTRING_START])) {
    return scan_string_start(scanner, lexer, valid_symbols);
  }

  return false;
}

void *tree_sitter_ouro_external_scanner_create(void) {
  Scanner *scanner = ts_calloc(1, sizeof(Scanner));
  array_init(&scanner->indents);
  array_init(&scanner->delimiters);
  array_push(&scanner->indents, 0);
  return scanner;
}

void tree_sitter_ouro_external_scanner_destroy(void *payload) {
  Scanner *scanner = (Scanner *)payload;
  array_delete(&scanner->indents);
  array_delete(&scanner->delimiters);
  ts_free(scanner);
}

/* Layout: [delimiter count][delimiters...][indents (skipping the base 0)
 * as little-endian uint16...]. */
unsigned tree_sitter_ouro_external_scanner_serialize(void *payload, char *buffer) {
  Scanner *scanner = (Scanner *)payload;
  size_t size = 0;

  size_t delimiter_count = scanner->delimiters.size;
  if (delimiter_count > UINT8_MAX) {
    delimiter_count = UINT8_MAX;
  }
  buffer[size++] = (char)delimiter_count;
  if (delimiter_count > 0) {
    memcpy(&buffer[size], scanner->delimiters.contents, delimiter_count);
  }
  size += delimiter_count;

  for (uint32_t i = 1; i < scanner->indents.size &&
                       size + 2 <= TREE_SITTER_SERIALIZATION_BUFFER_SIZE;
       i++) {
    uint16_t width = *array_get(&scanner->indents, i);
    buffer[size++] = (char)(width & 0xff);
    buffer[size++] = (char)(width >> 8);
  }
  return (unsigned)size;
}

void tree_sitter_ouro_external_scanner_deserialize(void *payload, const char *buffer,
                                                   unsigned length) {
  Scanner *scanner = (Scanner *)payload;
  array_delete(&scanner->delimiters);
  array_delete(&scanner->indents);
  array_push(&scanner->indents, 0);

  if (length == 0) {
    return;
  }
  size_t size = 0;
  size_t delimiter_count = (uint8_t)buffer[size++];
  if (delimiter_count > 0) {
    array_reserve(&scanner->delimiters, delimiter_count);
    scanner->delimiters.size = delimiter_count;
    memcpy(scanner->delimiters.contents, &buffer[size], delimiter_count);
    size += delimiter_count;
  }
  for (; size + 1 < length; size += 2) {
    uint16_t width = (uint16_t)((uint8_t)buffer[size] | ((uint8_t)buffer[size + 1] << 8));
    array_push(&scanner->indents, width);
  }
}
