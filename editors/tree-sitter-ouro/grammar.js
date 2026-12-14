/**
 * Tree-sitter grammar for Ouro (v0 surface, plus records and type aliases).
 *
 * This grammar drives editor highlighting, indentation, and folding only.
 * The compiler's hand-written parser (`compiler/src/syntax/`) is the
 * reference; a parity test (`compiler/tests/tree_sitter.rs`) checks that
 * every passing fixture parses here with no ERROR or MISSING nodes.
 *
 * Layout, so later forms slot in without a rewrite:
 * - `_declaration` lists the top-level forms: `def`, `record`, `type`;
 *   `enum`, `contract`, `module ... implements`, `posting`, and
 *   imports are added as further choices.
 * - The head words other than `def` (`record`, `type`, `enum`,
 *   `property`, `implements`) are soft keywords in the compiler; here they
 *   are keywords only where a declaration can start.
 * - `_statement` splits into `_simple_statement` (one line, ends with
 *   NEWLINE) and `_compound_statement` (header `:` block); `match` joins the
 *   compound ones.
 * - `expression` lists every expression form; primary expressions (atoms,
 *   brackets such as lists, tuples and comprehensions, and postfix forms)
 *   are separate. A comprehension's iterable and condition are
 *   `_or_expression`s (everything but a conditional expression), as in the
 *   compiler, so `for x in xs if p` reads `if p` as a filter.
 * - `_type` is shared by parameter, return, and binding annotations.
 *
 * Indentation (INDENT/DEDENT/NEWLINE) and string contents come from the
 * external scanner in `src/scanner.c`.
 */

const PREC = {
  lambda: -2,
  conditional: -1,
  or: 1,
  and: 2,
  not: 3,
  compare: 4,
  bit_or: 5,
  bit_and: 6,
  additive: 7,
  multiplicative: 8,
  unary: 9,
  power: 10,
  call: 11,
};

/** One or more `rule`, separated by commas, with an optional trailing comma. */
function sep1(rule, sep) {
  return seq(rule, repeat(seq(sep, rule)));
}

function commaSep1(rule) {
  return seq(rule, repeat(seq(',', rule)), optional(','));
}

function commaSep(rule) {
  return optional(commaSep1(rule));
}

module.exports = grammar({
  name: 'ouro',

  externals: $ => [
    $._newline,
    $._indent,
    $._dedent,
    $._string_start,
    $._fstring_start,
    $.string_content,
    $._string_end,
    $.docstring,
    $.quote_start,
    $._quote_block_start,
  ],

  extras: $ => [$.comment, /[ \t\f\r\n]/],

  word: $ => $.identifier,

  supertypes: $ => [$.expression],

  rules: {
    module: $ => repeat(choice($._import, $._declaration)),

    // ----- imports --------------------------------------------------------

    _import: $ => choice($.import_statement, $.import_from_statement),

    /** `import a.b` */
    import_statement: $ => seq(
      'import',
      field('module', $.dotted_name),
      $._newline,
    ),

    /** `from a.b import x, y` */
    import_from_statement: $ => seq(
      'from',
      field('module', $.dotted_name),
      'import',
      choice(
        commaSep1(field('name', $.identifier)),
        seq('(', commaSep1(field('name', $.identifier)), ')'),
      ),
      $._newline,
    ),

    dotted_name: $ => sep1($.identifier, '.'),

    // ----- declarations -------------------------------------------------

    _declaration: $ => choice(
      $.function_definition,
      $.extern_definition,
      $.record_definition,
      $.enum_definition,
      $.type_alias,
      $.contract_definition,
      $.module_definition,
      $.posting_definition,
      $.implementation_definition,
      $.constant_definition,
      $.model_declaration,
      $.macro_definition,
      $.form_declaration,
    ),

    /** `extern def f[T](x: int) -> int`: a runtime function, in shipped modules. */
    extern_definition: $ => seq(
      'extern',
      'def',
      field('name', $.identifier),
      optional(field('type_parameters', $.type_parameters)),
      field('parameters', $.parameters),
      '->',
      field('return_type', $._type),
      $._newline,
    ),

    /** `macro name(use: Use) -> Syntax:`; `and`, `or` and `elif` are macros too. */
    macro_definition: $ => seq(
      'macro',
      field('name', choice($.identifier, alias(choice('and', 'or', 'elif'), $.identifier))),
      field('parameters', $.parameters),
      optional(seq('->', field('return_type', $._type))),
      ':',
      field('body', $.block),
    ),

    /**
     * `group posts(path="/p")`, `detail posts(post) -> T:`,
     * `action posts.delete(post) -> None raises E:`. The head word is a soft
     * keyword; `group` has no body, the others may. A macro is used the
     * same way: `field_names point_fields on Point`.
     */
    form_declaration: $ => seq(
      field('head', $.identifier),
      field('name', $.form_name),
      optional(seq('on', field('target', $.form_name))),
      optional(field('parameters', $.form_parameters)),
      optional(seq('->', field('return_type', $._type), optional('lends'))),
      optional(field('raises', $.raises_clause)),
      choice(
        $._newline,
        seq(':', field('body', alias($.form_block, $.block))),
      ),
    ),

    /** A form body; a `dependency` may start it with a docstring. */
    form_block: $ => seq(
      $._indent,
      optional(seq(field('doc', $.docstring), $._newline)),
      repeat1(choice($._statement, $.function_definition)),
      $._dedent,
    ),

    /**
     * `model User(table="users"):` + record fields (from `orm`). The `model`
     * word is a soft keyword, like the other form heads.
     */
    model_declaration: $ => seq(
      field('head', alias('model', $.identifier)),
      field('name', $.form_name),
      field('parameters', $.form_parameters),
      ':',
      field('body', $.record_body),
    ),

    form_name: $ => sep1($.identifier, '.'),

    form_parameters: $ => seq('(', commaSep($.form_parameter), ')'),

    /** `post`, `input: T`, or a setting `path="/posts"`. */
    form_parameter: $ => seq(
      field('name', $.identifier),
      optional(choice(
        seq(':', field('type', $._type)),
        seq('=', field('value', $.expression)),
      )),
    ),

    /** `NAME = e` or `NAME: T = e`, at top level or in a module/posting. */
    constant_definition: $ => seq(
      optional('private'),
      field('name', $.identifier),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $.expression),
      $._newline,
    ),

    /** `contract Name[T]:` + required constants, hook signatures, defaults. */
    contract_definition: $ => seq(
      'contract',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      optional(field('type_parameters', $.type_parameters)),
      optional($.derive_clause),
      ':',
      field('body', $.contract_body),
    ),

    /** `(derive=macro)` after a contract's name. */
    derive_clause: $ => seq('(', 'derive', '=', field('macro', $.identifier), ')'),

    contract_body: $ => seq($._indent, repeat1($._contract_member), $._dedent),

    _contract_member: $ => choice(
      seq($.field_declaration, $._newline),
      $.function_signature,
      $.function_definition,
    ),

    /** A required hook: `def name(subject: T) -> str` with no body. */
    function_signature: $ => seq(
      'def',
      field('name', $.identifier),
      field('parameters', $.parameters),
      '->',
      field('return_type', $._type),
      optional('lends'),
      optional(field('raises', $.raises_clause)),
      $._newline,
    ),

    /** `raises E1 | E2` after a return type. */
    raises_clause: $ => seq('raises', field('types', $._type)),

    /** `module Name implements Contract[T]:` + constants and hooks. */
    module_definition: $ => seq(
      'module',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      field('relation', $.implements_clause),
      ':',
      field('body', $.implementation_body),
    ),

    /** `posting Name(Source):` + `id = "..."` and hooks. */
    posting_definition: $ => seq(
      'posting',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      '(',
      field('source', $._type),
      ')',
      ':',
      field('body', $.implementation_body),
    ),

    /** `[T: C] Field[T, V] implements Gt[V, R]:` + hooks: a contract implemented outside the type's declaration. */
    implementation_definition: $ => seq(
      optional(field('type_parameters', $.type_parameters)),
      field('type', $._type),
      field('relation', $.implements_clause),
      ':',
      field('body', $.implementation_body),
    ),

    implementation_body: $ => seq(
      $._indent,
      repeat1(choice($.constant_definition, $.function_definition)),
      $._dedent,
    ),

    function_definition: $ => seq(
      optional('private'),
      'def',
      field('name', choice($.identifier, $.hole)),
      optional(field('type_parameters', $.type_parameters)),
      field('parameters', $.parameters),
      optional(seq('->', field('return_type', $._type))),
      optional('lends'),
      optional(field('raises', $.raises_clause)),
      ':',
      field('body', choice($.block, $.stub)),
    ),

    /** `...` in place of a body: declared, not written yet. */
    stub: $ => seq('...', $._newline),

    /** `[T]`, `[A, B]`, `[T: Eq]` after a `def`, `record` or `enum` name. */
    type_parameters: $ => seq('[', commaSep1($.type_parameter), ']'),

    type_parameter: $ => seq(
      field('name', alias($.identifier, $.type_identifier)),
      optional(seq(':', field('bound', $._type))),
    ),

    parameters: $ => seq('(', commaSep($.parameter), ')'),

    /** `name: T` or `name: T = default`; a method's `self` has no type. In a quote the name may be a hole, and a hole alone stands for parameters. */
    parameter: $ => seq(
      field('name', choice($.identifier, $.hole)),
      optional(seq(':', field('type', $._type))),
      optional(seq('=', field('default', $.expression))),
    ),

    /**
     * `record Name:` / `record Name implements Eq:` + members, or a record
     * that wraps one value: `record Name(Base)`, optionally with a body of
     * methods and properties.
     */
    record_definition: $ => seq(
      optional('private'),
      'record',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      choice(
        seq(
          optional(field('type_parameters', $.type_parameters)),
          optional(field('relation', $.implements_clause)),
          ':',
          field('body', $.record_body),
        ),
        seq(
          '(',
          field('value', $._type),
          ')',
          optional(field('relation', $.implements_clause)),
          choice($._newline, seq(':', field('body', $.record_body))),
        ),
      ),
    ),

    /** `enum Name[T]:` / `enum Name implements Eq:` + cases. */
    enum_definition: $ => seq(
      optional('private'),
      'enum',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      optional(field('type_parameters', $.type_parameters)),
      optional(field('relation', $.implements_clause)),
      ':',
      field('body', $.enum_body),
    ),

    enum_body: $ => seq($._indent, repeat1(choice($.enum_case, $.function_definition)), $._dedent),

    /** `Empty` or `Circle(radius: int, ...)`. */
    enum_case: $ => seq(
      field('name', $.identifier),
      optional(field('fields', $.case_fields)),
      $._newline,
    ),

    case_fields: $ => seq('(', commaSep($.case_field), ')'),

    case_field: $ => seq(
      field('name', $.identifier),
      ':',
      field('type', $._type),
    ),

    implements_clause: $ => seq('implements', commaSep1(field('target', $._type))),

    record_body: $ => seq(
      $._indent,
      choice(
        seq(field('doc', $.docstring), $._newline, repeat($._record_member)),
        repeat1($._record_member),
      ),
      $._dedent,
    ),

    _record_member: $ => choice(
      seq(
        $.field_declaration,
        $._newline,
        optional(seq($._indent, field('doc', $.docstring), $._newline, $._dedent)),
      ),
      $.function_definition,
      $.property_definition,
      seq($.hole, $._newline),
      seq(alias($.quote_field, $.field_declaration), $._newline),
    ),

    /** `name: T` or `name: T = default`. */
    field_declaration: $ => seq(
      optional('private'),
      field('name', $.identifier),
      ':',
      field('type', $._type),
      optional(seq('=', field('default', $.expression))),
    ),

    property_definition: $ => seq(
      optional('private'),
      'property',
      field('name', choice($.identifier, $.hole)),
      field('parameters', $.parameters),
      '->',
      field('return_type', $._type),
      ':',
      field('body', choice($.block, $.stub)),
    ),

    /** `type Cents = int` */
    type_alias: $ => seq(
      optional('private'),
      'type',
      field('name', choice(alias($.identifier, $.type_identifier), $.hole)),
      '=',
      field('value', $._type),
      $._newline,
    ),

    // ----- types --------------------------------------------------------

    _type: $ => choice($._primary_type, $.union_type),

    _primary_type: $ => choice(
      alias($.identifier, $.type_identifier),
      $.generic_type,
      $.rust_type,
      $.none,
      $.function_type,
      $.parenthesized_type,
      $.hole,
    ),

    /** `fn(A, B) -> R raises E`: `raises` belongs to the nearest `fn`. */
    function_type: $ => prec.right(seq(
      'fn',
      '(',
      commaSep(choice($._type, $.function_type_parameter)),
      ')',
      '->',
      field('return_type', $._type),
      optional('lends'),
      optional(field('raises', $.raises_clause)),
    )),

    /** `name: T` or `name: T = ...` in a function type. */
    function_type_parameter: $ => seq(
      field('name', $.identifier),
      ':',
      field('type', $._type),
      optional(seq('=', '...')),
    ),

    /** `(fn(int) -> int) | None` */
    parenthesized_type: $ => seq('(', $._type, ')'),

    /** `int | None`, `A | B | C`: flat, like the compiler's AST. */
    union_type: $ => prec.right(1, seq($._primary_type, repeat1(seq('|', $._primary_type)))),

    /** `Name[T, ...]`. */
    generic_type: $ => seq(
      field('name', alias($.identifier, $.type_identifier)),
      field('arguments', $.type_arguments),
    ),

    /** `rust.Name` or `rust.Name[T, ...]`: a Rust type from the runtime crate. */
    rust_type: $ => seq(
      field('namespace', alias('rust', $.namespace)),
      '.',
      field('name', alias($.identifier, $.type_identifier)),
      optional(field('arguments', $.type_arguments)),
    ),

    type_arguments: $ => seq('[', commaSep1($._type), ']'),

    // ----- blocks and statements ----------------------------------------

    block: $ => seq($._indent, repeat1($._statement), $._dedent),

    _statement: $ => choice($._simple_statement, $._compound_statement),

    _simple_statement: $ => seq(
      choice(
        $.binding,
        $.return_statement,
        $.raise_statement,
        $.yield_statement,
        $.pass_statement,
        $.expression_statement,
      ),
      $._newline,
    ),

    _compound_statement: $ => choice(
      $.return_quote,
      $.quote_binding,
      $.if_statement,
      $.match_statement,
      $.try_statement,
      $.with_statement,
      $.except_binding,
    ),

    /** `x = e`, `x: T = e`, `_ = e`, `a, b = e`. */
    binding: $ => seq(
      field('name', choice($.identifier, $.target_list)),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $.expression),
    ),

    /**
     * `x = e except err:` + block, or `x = e except: return None` on one
     * line. The clause's own statement or block ends the line.
     */
    except_binding: $ => seq(
      field('name', choice($.identifier, $.target_list)),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $.expression),
      field('except', $.except_clause),
    ),

    except_clause: $ => seq(
      'except',
      optional(field('name', $.identifier)),
      ':',
      choice(
        field('body', $.block),
        seq(field('body', $._simple_statement)),
      ),
    ),

    return_statement: $ => seq('return', optional(field('value', $.expression))),

    /** `return quote:` + a block of statements or declarations. */
    return_quote: $ => seq('return', field('value', $.quote_block)),

    /** `q = quote:` + a block. */
    quote_binding: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $.quote_block),
    ),

    quote_block: $ => seq(
      alias($._quote_block_start, $.quote_start),
      field('body', choice($.block, alias($.quote_declarations, $.block), alias($.quote_arm, $.block))),
    ),

    /** A `case` arm, for splicing into a `match`. */
    quote_arm: $ => seq($._indent, $.case_clause, $._dedent),

    /**
     * Declarations. The first starts with a keyword, or is a constant or
     * field named by a hole, so the block can't be statements; after it a
     * hole on its own line stands for declarations.
     */
    quote_declarations: $ => seq(
      $._indent,
      choice(
        seq($._quote_declaration, repeat($._quote_item)),
        seq($._quote_hole_named, repeat($._quote_item)),
      ),
      $._dedent,
    ),

    _quote_declaration: $ => choice(
      $.function_definition,
      $.record_definition,
      $.enum_definition,
      $.type_alias,
      $.contract_definition,
      $.macro_definition,
      $.property_definition,
    ),

    _quote_hole_named: $ => choice(
      alias($.quote_constant, $.constant_definition),
      seq(alias($.quote_field, $.field_declaration), $._newline),
    ),

    _quote_item: $ => choice(
      $._quote_declaration,
      $._quote_hole_named,
      seq($.hole, $._newline),
      seq($.field_declaration, $._newline),
    ),

    /** `{n} = value`, a top-level constant named by a hole. */
    quote_constant: $ => seq(
      field('name', $.hole),
      '=',
      field('value', $.expression),
      $._newline,
    ),

    /** `{n}: T = default`, a field named by a hole. */
    quote_field: $ => seq(
      field('name', $.hole),
      ':',
      field('type', $._type),
      optional(seq('=', field('default', $.expression))),
    ),

    /** `quote: e`, code as a value, with `{e}` and `{..es}` holes. */
    quote: $ => seq(
      $.quote_start,
      field('body', choice($.expression, alias($.quote_argument, $.keyword_argument))),
    ),

    /** `quote: name=value` or `quote: {n}=value`, an argument for a call. */
    quote_argument: $ => seq(
      field('name', choice($.identifier, $.hole)),
      '=',
      field('value', $.expression),
    ),


    hole: $ => seq('{', optional('..'), field('value', $.expression), '}'),

    /** `raise error`, or a bare `raise` to re-raise the error being handled. */
    raise_statement: $ => seq('raise', optional(field('value', $.expression))),

    /** `try:` block and one or more `except` arms. */
    try_statement: $ => seq(
      'try',
      ':',
      field('body', $.block),
      repeat1(field('handler', $.except_arm)),
    ),

    /** `except [pattern [if guard]]:` + block, or one statement on the line. */
    except_arm: $ => seq(
      'except',
      optional(field('pattern', $._pattern)),
      optional(field('guard', $.guard)),
      ':',
      choice(
        field('body', $.block),
        field('body', $._simple_statement),
      ),
    ),

    /** `yield e`, `name = yield e`, `_ = yield e` in a lending def. */
    yield_statement: $ => seq(
      optional(seq(field('name', $.identifier), '=')),
      'yield',
      field('value', $.expression),
    ),

    /** `with f(x) as name:` + block; `_` discards the lent value. */
    with_statement: $ => seq(
      'with',
      field('call', $.expression),
      'as',
      field('name', $.identifier),
      ':',
      field('body', $.block),
    ),

    pass_statement: _ => 'pass',

    expression_statement: $ => $.expression,

    if_statement: $ => seq(
      'if',
      field('condition', $.expression),
      ':',
      field('consequence', $.block),
      repeat(field('alternative', $.elif_clause)),
      optional(field('alternative', $.else_clause)),
    ),

    elif_clause: $ => seq(
      'elif',
      field('condition', $.expression),
      ':',
      field('consequence', $.block),
    ),

    else_clause: $ => seq('else', ':', field('body', $.block)),

    match_statement: $ => seq(
      'match',
      field('subject', $.expression),
      ':',
      field('body', $.match_body),
    ),

    match_body: $ => seq($._indent, repeat1(choice($.case_clause, seq($.hole, $._newline))), $._dedent),

    case_clause: $ => seq(
      'case',
      field('pattern', $._pattern),
      optional(field('guard', $.guard)),
      ':',
      field('body', $.block),
    ),

    guard: $ => seq('if', field('condition', $.expression)),

    // ----- patterns -----------------------------------------------------

    _pattern: $ => choice($.as_pattern, $.or_pattern, $._closed_pattern),

    /** `p as name` */
    as_pattern: $ => seq(
      choice($.or_pattern, $._closed_pattern),
      'as',
      field('alias', $.identifier),
    ),

    /** `1 | 2 | 3`: flat. */
    or_pattern: $ => seq(
      $._closed_pattern,
      repeat1(seq('|', $._closed_pattern)),
    ),

    // A bare name is a binding or `_`, or a unit case when capitalized (the
    // highlight query tells them apart).
    _closed_pattern: $ => choice(
      $.identifier,
      $.hole,
      $.integer,
      $.float,
      $.negative_pattern,
      $.string,
      $.true,
      $.false,
      $.none,
      $.constructor_pattern,
      $.tuple_pattern,
      $.list_pattern,
      $.parenthesized_pattern,
    ),

    negative_pattern: $ => seq('-', choice($.integer, $.float)),

    /**
     * `Circle(r)`, `Move(dx=dx, dy=0)`, `Empty()`; in `except`, the head may
     * carry type arguments: `Problem[int]`, `Problem[int](value=v)`.
     */
    constructor_pattern: $ => choice(
      seq(
        field('name', choice($.identifier, $.hole)),
        optional(field('type_arguments', $.type_arguments)),
        field('arguments', $.pattern_arguments),
      ),
      seq(
        field('name', $.identifier),
        field('type_arguments', $.type_arguments),
      ),
    ),

    pattern_arguments: $ => seq(
      '(',
      commaSep(choice($._pattern, $.keyword_pattern)),
      ')',
    ),

    keyword_pattern: $ => seq(
      field('name', $.identifier),
      '=',
      field('pattern', $._pattern),
    ),

    /** `(a, b)`: at least two elements. */
    tuple_pattern: $ => seq(
      '(',
      $._pattern,
      repeat1(seq(',', $._pattern)),
      optional(','),
      ')',
    ),

    /** `[]`, `[a, b]`, `[first, *rest]`, `[*_]`. */
    list_pattern: $ => seq(
      '[',
      commaSep(choice($._pattern, $.rest_pattern)),
      ']',
    ),

    rest_pattern: $ => seq('*', field('name', $.identifier)),

    parenthesized_pattern: $ => seq('(', $._pattern, ')'),

    // ----- expressions --------------------------------------------------

    expression: $ => choice(
      $.lambda,
      $.conditional_expression,
      $._or_expression,
    ),

    _or_expression: $ => choice(
      $.boolean_operator,
      $.not_operator,
      $.comparison_operator,
      $.binary_operator,
      $.unary_operator,
      $._primary_expression,
    ),

    _primary_expression: $ => choice(
      $.identifier,
      $.integer,
      $.float,
      $.true,
      $.false,
      $.none,
      $.string,
      $.fstring,
      $.parenthesized_expression,
      $.list,
      $.tuple,
      $.list_comprehension,
      $.dictionary,
      $.dictionary_comprehension,
      $.call,
      $.attribute,
      $.subscript,
      $.quote,
      $.hole,
    ),

    /** `fn(x, y: int) -> int => body`; the body extends as far as it can. */
    lambda: $ => prec.right(PREC.lambda, seq(
      'fn',
      '(',
      commaSep($.lambda_parameter),
      ')',
      optional(seq('->', field('return_type', $._type))),
      '=>',
      field('body', $.expression),
    )),

    lambda_parameter: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('type', $._type))),
    ),

    /** `then if condition else otherwise` (right-associative). */
    conditional_expression: $ => prec.right(PREC.conditional, seq(
      field('consequence', $.expression),
      'if',
      field('condition', $.expression),
      'else',
      field('alternative', $.expression),
    )),

    boolean_operator: $ => choice(
      prec.left(PREC.or, seq(
        field('left', $.expression),
        field('operator', 'or'),
        field('right', $.expression),
      )),
      prec.left(PREC.and, seq(
        field('left', $.expression),
        field('operator', 'and'),
        field('right', $.expression),
      )),
    ),

    not_operator: $ => prec(PREC.not, seq('not', field('argument', $.expression))),

    // The compiler rejects chained comparisons with a guiding error; the
    // editor grammar accepts them so highlighting stays intact.
    comparison_operator: $ => prec.left(PREC.compare, seq(
      field('left', $.expression),
      field('operator', choice('==', '!=', '<', '<=', '>', '>=', 'is', seq('is', 'not'), 'in', seq('not', 'in'))),
      field('right', $.expression),
    )),

    binary_operator: $ => {
      const table = [
        [prec.left, PREC.bit_or, '|'],
        [prec.left, PREC.bit_and, '&'],
        [prec.left, PREC.additive, choice('+', '-')],
        [prec.left, PREC.multiplicative, choice('*', '/', '//', '%')],
        [prec.right, PREC.power, '**'],
      ];
      return choice(...table.map(([assoc, p, op]) => assoc(p, seq(
        field('left', $.expression),
        field('operator', op),
        field('right', $.expression),
      ))));
    },

    unary_operator: $ => prec(PREC.unary, seq(
      field('operator', choice('-', '~')),
      field('argument', $.expression),
    )),

    parenthesized_expression: $ => seq('(', $.expression, ')'),

    /** `[a, b, c]`, `[]`. */
    list: $ => seq('[', commaSep(choice($.expression, $.list_spread)), ']'),

    list_spread: $ => seq('*', $.expression),

    /** `(a, b)`: at least two elements. */
    tuple: $ => seq(
      '(',
      $.expression,
      repeat1(seq(',', $.expression)),
      optional(','),
      ')',
    ),

    /** `{k: v, ...}`, `{}`. */
    dictionary: $ => seq('{', commaSep($.pair), '}'),

    pair: $ => seq(
      field('key', $.expression),
      ':',
      field('value', $.expression),
    ),

    /** `{k: v for k, v in d.items() if p(v)}`. */
    dictionary_comprehension: $ => seq(
      '{',
      field('body', $.pair),
      $.for_in_clause,
      repeat(choice($.for_in_clause, $.if_clause)),
      '}',
    ),

    /** `[f(x) for x in xs if p(x) for y in ys]`. */
    list_comprehension: $ => seq(
      '[',
      field('body', $.expression),
      $.for_in_clause,
      repeat(choice($.for_in_clause, $.if_clause)),
      ']',
    ),

    // The clauses outrank `expression`, so the `if` after an iterable or a
    // condition starts a filter, never a conditional expression.
    for_in_clause: $ => prec(1, seq(
      'for',
      field('left', choice($.identifier, $.target_list, seq('(', $.target_list, ')'))),
      'in',
      field('right', $._or_expression),
    )),

    /** `a, b`: the names (or `_`) a tuple is taken apart into. */
    target_list: $ => seq($.identifier, repeat1(seq(',', $.identifier))),

    if_clause: $ => prec(1, seq('if', $._or_expression)),

    call: $ => prec(PREC.call, seq(
      field('function', $._primary_expression),
      field('arguments', $.argument_list),
    )),

    argument_list: $ => seq(
      '(',
      commaSep(choice($.expression, $.keyword_argument)),
      ')',
    ),

    keyword_argument: $ => seq(
      field('name', choice($.identifier, $.hole)),
      '=',
      field('value', $.expression),
    ),

    attribute: $ => prec(PREC.call, seq(
      field('object', $._primary_expression),
      '.',
      field('attribute', choice($.identifier, $.hole)),
    )),

    subscript: $ => prec(PREC.call, seq(
      field('value', $._primary_expression),
      '[',
      choice(field('index', $.expression), $.slice),
      ']',
    )),

    /** `lo:hi`, `lo:`, `:hi` inside `xs[...]`. */
    slice: $ => seq(
      optional(field('start', $.expression)),
      ':',
      optional(field('stop', $.expression)),
    ),

    // ----- literals -----------------------------------------------------

    identifier: _ => /[_\p{XID_Start}][_\p{XID_Continue}]*/,

    integer: _ => token(choice(
      /0[xX][0-9a-fA-F_]+/,
      /0[oO][0-7_]+/,
      /0[bB][01_]+/,
      /[0-9][0-9_]*/,
    )),

    float: _ => token(choice(
      /[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9][0-9_]*)?/,
      /[0-9][0-9_]*[eE][+-]?[0-9][0-9_]*/,
    )),

    true: _ => 'True',
    false: _ => 'False',
    none: _ => 'None',

    // Strings end on the line they start. The scanner produces the quotes
    // and the literal runs; escapes and f-string interpolations are lexed
    // here.
    string: $ => seq(
      $._string_start,
      repeat(choice($.string_content, $.escape_sequence)),
      $._string_end,
    ),

    /** `f"..."`; `{{` and `}}` are part of `string_content`. */
    fstring: $ => seq(
      $._fstring_start,
      repeat(choice($.string_content, $.escape_sequence, $.interpolation)),
      $._string_end,
    ),

    interpolation: $ => seq(
      '{',
      field('expression', $.expression),
      optional(seq(':', field('format_spec', $.format_spec))),
      '}',
    ),

    /** The literal text of a format spec such as `>8,` (JC-002). The
     * compiler checks it; here it is one token. */
    format_spec: _ => token.immediate(/[^{}"'\n]+/),

    escape_sequence: _ => token.immediate(prec(1, choice(
      /\\x[0-9a-fA-F]{2}/,
      /\\u[0-9a-fA-F]{4}/,
      /\\U[0-9a-fA-F]{8}/,
      /\\[ntr0abfv\\'"]/,
    ))),

    comment: _ => token(seq('#', /.*/)),
  },
});
