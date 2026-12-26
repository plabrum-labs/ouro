#!/usr/bin/env node
// Writes ouro.tmLanguage.json: words and operators from the tree-sitter highlights, structure from here.
import { readFileSync, writeFileSync } from 'node:fs';

const path = (p) => new URL(p, import.meta.url);
const query = process.argv[2] ?? path('../tree-sitter-ouro/queries/highlights.scm');

const SCOPES = {
  'keyword': 'keyword.other',
  'keyword.function': 'storage.type.function',
  'keyword.type': 'storage.type',
  'keyword.modifier': 'storage.modifier',
  'keyword.import': 'keyword.control.import',
  'keyword.return': 'keyword.control.return',
  'keyword.conditional': 'keyword.control.conditional',
  'keyword.conditional.ternary': 'keyword.control.conditional.ternary',
  'keyword.exception': 'keyword.control.exception',
  'keyword.repeat': 'keyword.control.loop',
  'keyword.operator': 'keyword.operator.word',
  'operator': 'keyword.operator',
  'punctuation.bracket': 'punctuation.section.bracket',
  'punctuation.delimiter': 'punctuation.separator',
  'punctuation.special': 'punctuation.section.embedded',
  'function.builtin': 'support.function.builtin',
  'type.builtin': 'support.type',
};
// Keywords only where their construct can occur; ordinary names elsewhere.
const SOFT = ['record', 'type', 'enum', 'contract', 'module', 'property', 'macro', 'extern', 'implements', 'match', 'case', 'on', 'private', 'lends'];

function fail(message) {
  console.error(`textmate: ${message}`);
  process.exit(1);
}

// Returns each quoted token with its capture, and the `#any-of?` word lists by capture.
function readHighlights(source) {
  const lexemes = source.match(/;.*|"(?:\\.|[^"\\])*"|[()\[\]]|[^\s()\[\]";]+/g).filter((l) => l[0] !== ';');
  let at = 0;
  const parse = () => {
    const lexeme = lexemes[at++];
    const node = lexeme === '(' || lexeme === '[' ? { open: lexeme, children: [] } : { atom: lexeme };
    if (node.open) {
      while (at < lexemes.length && lexemes[at] !== ')' && lexemes[at] !== ']') node.children.push(parse());
      at++;
    }
    // A predicate's `@name` is its argument, not a capture on the predicate.
    while (node.atom?.[0] !== '#' && /^[?*+]$|^@/.test(lexemes[at] ?? '')) {
      const suffix = lexemes[at++];
      if (suffix[0] === '@') node.capture ??= suffix.slice(1);
    }
    return node;
  };
  const tokens = new Map();
  const lists = {};
  const walk = (node, capture, nested) => {
    const own = node.capture ?? capture;
    if (node.atom?.[0] === '"') {
      const token = JSON.parse(node.atom);
      if (!own) return;
      if (!SCOPES[own]) fail(`no TextMate scope for @${own} (token ${node.atom}); add it to SCOPES`);
      if (!nested || !tokens.get(token)?.top) tokens.set(token, { capture: own, top: !nested });
    } else if (node.children?.[0]?.atom?.startsWith('#')) {
      const [predicate, target, ...words] = node.children;
      if (predicate.atom === '#any-of?') lists[target.atom.slice(1)] = words.map((w) => JSON.parse(w.atom));
    } else {
      node.children?.forEach((child) => walk(child, node.open === '[' ? own : undefined, nested || node.open === '('));
    }
  };
  while (at < lexemes.length) walk(parse(), undefined, false);
  return { tokens, lists };
}

const { tokens, lists } = readHighlights(readFileSync(query, 'utf8'));
const scope = (capture) => `${SCOPES[capture] ?? fail(`no TextMate scope for @${capture}`)}.ouro`;
const of = (token) => scope(tokens.get(token)?.capture ?? fail(`highlights.scm no longer has the token "${token}"`));
const builtins = (capture) => (lists[capture] ?? fail(`highlights.scm has no #any-of? list for @${capture}`)).join('|');
const escape = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

const NAME = '[^\\W\\d]\\w*';
const B = '(?<![\\w.])';
const E = '(?!\\w)';
// What can follow a soft keyword used as a name: `match if c else d`, `type and x`.
const NOT_OPERATOR = '(?!(?:if|and|or|not|in|is|else|for)\\b)';

const m = (match, name) => ({ match, name });
const captures = (names) => Object.fromEntries(names.flatMap((name, i) => (name ? [[i + 1, { name }]] : [])));
const cap = (match, ...names) => ({ match, captures: captures(names) });
const include = (...keys) => keys.map((key) => ({ include: `#${key}` }));

// One pattern per scope for the hard words, and one for all operators, longest first.
function derived() {
  const words = new Map();
  const symbols = new Map();
  for (const [token] of tokens) {
    const isWord = /^\w+$/.test(token);
    if (SOFT.includes(token) || (!isWord && /^[()\[\]{}]$/.test(token))) continue;
    const group = isWord ? words : symbols;
    group.set(of(token), [...(group.get(of(token)) ?? []), token]);
  }
  const alternatives = (list) => list.sort((a, b) => b.length - a.length || (a < b ? -1 : 1)).map(escape).join('|');
  return {
    keywords: [...words].map(([name, list]) => m(`${B}(?:${alternatives(list)})${E}`, name)),
    operators: [...symbols].map(([name, list]) => m(alternatives(list), name)),
  };
}
const { keywords, operators } = derived();

const escapes = m('\\\\(?:x[0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|U[0-9a-fA-F]{8}|[ntr0abfv\\\\\'"])', 'constant.character.escape.ouro');
const punct = { 0: { name: of('{') } };
const bracket = (open, close, stop, patterns) => ({
  begin: escape(open),
  end: `${escape(close)}${stop}`,
  beginCaptures: { 0: { name: scope('punctuation.bracket') } },
  endCaptures: { 0: { name: scope('punctuation.bracket') } },
  patterns,
});

const repository = {
  comment: m('#.*', 'comment.line.number-sign.ouro'),
  docstring: { begin: '"""', end: '"""', name: 'string.quoted.docstring.ouro', patterns: [escapes, { match: '\\\\.' }] },
  number: {
    patterns: [
      m(`(?<!\\w)(?:0[xX][0-9a-fA-F_]+|0[oO][0-7_]+|0[bB][01_]+)${E}`, 'constant.numeric.integer.ouro'),
      m(`(?<!\\w)[0-9][0-9_]*(?:\\.[0-9][0-9_]*(?:[eE][+-]?[0-9][0-9_]*)?|[eE][+-]?[0-9][0-9_]*)${E}`, 'constant.numeric.float.ouro'),
      m(`(?<!\\w)[0-9][0-9_]*${E}`, 'constant.numeric.integer.ouro'),
    ],
  },
};

// Strings end with their line. Inside an f-string's braces everything also ends at its quote.
const QUOTES = { dq: '"', sq: "'" };
for (const [key, quote] of Object.entries(QUOTES)) {
  const kind = key === 'dq' ? 'double' : 'single';
  const stop = `|(?=${quote})|(?=$)`;
  repository[`string-${key}`] = { begin: quote, end: `${quote}|(?=$)`, name: `string.quoted.${kind}.ouro`, patterns: [escapes] };
  repository[`fstring-${key}`] = {
    begin: `(?<!\\w)[fF]${quote}`,
    end: `${quote}|(?=$)`,
    name: `string.quoted.${kind}.interpolated.ouro`,
    patterns: [
      escapes,
      m('\\{\\{|\\}\\}', 'constant.character.escape.ouro'),
      {
        begin: '\\{',
        end: `\\}${stop}`,
        beginCaptures: punct,
        endCaptures: punct,
        contentName: 'meta.embedded.expression.ouro',
        patterns: [cap(`(:)([^{}"'\\n]*)(?=\\})`, of('{'), 'constant.other.format-spec.ouro'), ...include(`expression-${key}`)],
      },
    ],
  };
  repository[`brackets-${key}`] = {
    patterns: [
      bracket('(', ')', stop, include(`arguments`, `expression-${key}`)),
      bracket('[', ']', stop, include(`expression-${key}`)),
      bracket('{', '}', stop, include(`expression-${key}`)),
    ],
  };
}

repository.brackets = {
  patterns: [
    bracket('(', ')', '', include('comment', 'arguments', 'expression')),
    bracket('[', ']', '', include('comment', 'expression')),
    bracket('{', '}', '', include('comment', 'expression')),
  ],
};

// In a call, `quote: x` quotes `x`; a parameter named `quote` is followed by a type.
const QUOTE_ARGUMENT = '(?!quote\\s*:(?!\\s*(?:(?:int|float|bool|str|list|tuple|dict|fn|rust)\\b)))';
// `name=` and `name:` directly inside parentheses.
repository.arguments = {
  patterns: [cap(`(?:(?<=[(,])|^)\\s*(?!(?:self|_)\\b)${QUOTE_ARGUMENT}(${NAME})(?=\\s*(?::|=(?![=>])))`, 'variable.parameter.ouro')],
};

const atoms = [
  ...include('docstring', 'fstring-dq', 'fstring-sq', 'string-dq', 'string-sq', 'number'),
  m(`${B}quote(?::(?=[ \\t]*[^\\s#])|(?=[ \\t]+${NAME}[ \\t]*:[ \\t]*(?:#.*)?$))`, scope('keyword')),
  // Fixed-width lookbehinds: a type or `)` comes before `lends`, not a keyword.
  m(`(?<=[\\w\\])] )${['return', 'yield', 'raise', 'and', 'or', 'not', 'in', 'is', 'if', 'else', 'match', 'case', 'with', 'as'].map((w) => `(?<!\\b${w} )`).join('')}lends(?=\\s*(?:[:#=,)\\]]|$|raises\\b))`, of('lends')),
  m(`(?<=[\\w\\])}] )implements(?=\\s+${NOT_OPERATOR}${NAME}|\\s*\\{)`, of('implements')),
  cap(`${B}(def)[ \\t]+(${NAME})`, of('def'), 'entity.name.function.ouro'),
  ...keywords,
  m(`${B}pass${E}`, scope('keyword')),
  m(`${B}(?:True|False|None)${E}`, 'constant.language.ouro'),
  m(`${B}(?:self|_)${E}`, 'variable.language.ouro'),
  m('\\.\\.\\.', 'constant.language.ellipsis.ouro'),
  m(`\\.\\.(?=${NAME})`, of('..')),
  cap(`${B}([A-Z]\\w*)(\\.)([A-Z]\\w*)`, 'entity.name.type.ouro', of('.'), 'entity.name.type.constructor.ouro'),
  cap(`(\\.)(${NAME})(?=\\()`, of('.'), 'entity.name.function.method.ouro'),
  cap(`(\\.)(${NAME})`, of('.'), 'variable.other.member.ouro'),
  m(`${B}(?:${builtins('function.builtin')})(?=\\()`, scope('function.builtin')),
  m(`${B}(?:${builtins('type.builtin')})${E}`, scope('type.builtin')),
  m(`${B}rust(?=\\.)`, 'entity.name.namespace.ouro'),
  m(`${B}[A-Z][A-Z0-9_]+${E}`, 'variable.other.constant.ouro'),
  m(`${B}[A-Z]\\w*(?=\\()`, 'entity.name.type.constructor.ouro'),
  m(`${B}[A-Z]\\w*`, 'entity.name.type.ouro'),
  m(`${B}${NAME}(?=\\()`, 'entity.name.function.ouro'),
];
const tail = [...operators, m('[()\\[\\]{}]', scope('punctuation.bracket'))];
repository.expression = { patterns: [...atoms, ...include('brackets'), ...tail] };
for (const key of Object.keys(QUOTES)) {
  repository[`expression-${key}`] = { patterns: [...atoms, ...include(`brackets-${key}`), ...tail] };
}

// A soft keyword that starts a header line: `match x:`, but not `match = f()`.
const header = (word) => cap(`^\\s*(${word})(?=[ \\t]+${NOT_OPERATOR}(?![=.,:)\\]])\\S.*(?::[ \\t]*(?:#.*)?|[(\\[{|,][ \\t]*)$)`, scope('keyword.conditional'));
const declaration = (word, name, after = '') => cap(`^\\s*(?:(private)[ \\t]+)?(${word})[ \\t]+(?:(${NAME})${after}|(?=\\{))`, of('private'), of(word), name);

repository.statement = {
  patterns: [
    // A quoted expression is never a statement, so this is a field or binding.
    cap('^\\s*(quote)(?=[ \\t]*:)', 'variable.other.ouro'),
    cap('(?:^\\s*|(?<=^private ))(extern)(?=[ \\t]+def\\b)', of('extern')),
    ...['record', 'enum', 'contract', 'module'].map((word) => declaration(word, 'entity.name.type.ouro')),
    declaration('type', 'entity.name.type.ouro', '(?=[ \\t]*[=\\[])'),
    declaration('property', 'entity.name.function.ouro'),
    cap(`^\\s*(private)(?=[ \\t]+${NOT_OPERATOR}${NAME})`, of('private')),
    cap(`^(macro)[ \\t]+(${NAME})`, of('macro'), 'entity.name.function.macro.ouro'),
    header('match'),
    header('case'),
    cap(`^(from|import)[ \\t]+(${NAME}(?:\\.${NAME})*)`, of('import'), 'entity.name.namespace.ouro'),
    cap(`(?:^|^private )(?!_\\b)(${NAME})(?=[ \\t]*(?::[^=\\n]+)?=(?!=))`, 'variable.other.constant.ouro'),
    // A macro use: `dependency user(...)`, `field_names point_fields on Point`.
    cap(
      `^(?!(?:${[...tokens.keys()].filter((t) => /^\w+$/.test(t) && !SOFT.includes(t)).join('|')}|pass)\\b)(${NAME})[ \\t]+(?!implements\\b)${NOT_OPERATOR}(${NAME}(?:\\.${NAME})*)(?:[ \\t]+(on)(?=[ \\t]+${NAME}))?`,
      scope('keyword'), 'entity.name.function.ouro', of('on'),
    ),
  ],
};

const grammar = {
  comment: 'Generated by editors/textmate/generate.mjs (`just textmate`); do not edit.',
  name: 'Ouro',
  scopeName: 'source.ouro',
  fileTypes: ['ouro'],
  patterns: include('comment', 'statement', 'expression'),
  repository,
};
writeFileSync(path('ouro.tmLanguage.json'), `${JSON.stringify(grammar, null, 2)}\n`);
