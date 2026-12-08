; Highlight captures for Ouro, using Neovim's standard capture names.
; Later patterns win over earlier ones for the same node.

(identifier) @variable

((identifier) @variable.builtin
  (#eq? @variable.builtin "_"))

; Functions

(function_definition
  name: (identifier) @function)

(form_declaration
  head: (identifier) @keyword
  name: (form_name (identifier) @function))

(macro_definition
  name: (identifier) @function.macro)

(extern_definition
  name: (identifier) @function)

(hole ["{" "}" ".."] @punctuation.special)

(model_declaration
  head: (identifier) @keyword
  name: (form_name (identifier) @type))

(call
  function: (identifier) @function.call)

(call
  function: (attribute
    attribute: (identifier) @function.method.call))

; A call of a capitalized name constructs a record (or wraps a value in one).
((call
  function: (identifier) @constructor)
  (#lua-match? @constructor "^[A-Z]"))

((call
  function: (identifier) @function.builtin)
  (#any-of? @function.builtin
    "print" "str" "int" "float" "bool" "replace" "len" "join"
    "chars" "split" "parse_int" "strip" "now" "min" "max"
    "checked_add" "checked_sub" "checked_mul" "checked_div"
    "checked_mod" "checked_pow" "exp" "log"))

(parameter
  name: (identifier) @variable.parameter)

(lambda_parameter
  name: (identifier) @variable.parameter)

(keyword_argument
  name: (identifier) @variable.parameter)

(attribute
  attribute: (identifier) @variable.member)

; Records

(record_body
  (function_definition
    name: (identifier) @function.method))

(property_definition
  name: (identifier) @function.method)

(field_declaration
  name: (identifier) @variable.member)

((identifier) @variable.builtin
  (#eq? @variable.builtin "self"))

; Types

(type_identifier) @type
(rust_type namespace: (namespace) @namespace)

(record_definition name: (type_identifier) @type.definition)
(type_alias name: (type_identifier) @type.definition)

((type_identifier) @type.builtin
  (#any-of? @type.builtin "int" "float" "bool" "str" "list" "tuple" "dict"))

(_ type: (none) @type.builtin)
(function_definition return_type: (none) @type.builtin)
(function_signature return_type: (none) @type.builtin)
(property_definition return_type: (none) @type.builtin)
(record_definition value: (none) @type.builtin)
(type_alias value: (none) @type.builtin)
(union_type (none) @type.builtin)
(type_arguments (none) @type.builtin)

; Enums and patterns (after the generic rules above, so these win)

; `Shape.Circle(...)`, `Account.SUPPLIES_EXPENSE`
((attribute
  object: (identifier) @type
  attribute: (identifier) @constructor)
  (#lua-match? @type "^[A-Z]")
  (#lua-match? @constructor "^[A-Z]"))

((call
  function: (attribute
    object: (identifier) @type
    attribute: (identifier) @constructor))
  (#lua-match? @type "^[A-Z]")
  (#lua-match? @constructor "^[A-Z]"))

(enum_case
  name: (identifier) @constructor)

(case_field
  name: (identifier) @variable.member)

(constructor_pattern
  name: (identifier) @constructor)

(keyword_pattern
  name: (identifier) @variable.member)

; A capitalized bare name in a pattern is a unit case; others bind.
(case_clause pattern: (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(or_pattern (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(as_pattern (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(pattern_arguments (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(keyword_pattern pattern: (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(tuple_pattern (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(list_pattern (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(parenthesized_pattern (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(case_clause pattern: (as_pattern alias: (identifier) @variable))
(except_arm pattern: (identifier) @constructor (#lua-match? @constructor "^[A-Z]"))
(except_arm pattern: (as_pattern alias: (identifier) @variable))
(rest_pattern name: (identifier) @variable)
(negative_pattern "-" @operator)
(rest_pattern "*" @operator)

(type_parameter name: (type_identifier) @type.definition)
(contract_definition name: (type_identifier) @type.definition)
(module_definition name: (type_identifier) @type.definition)
(posting_definition name: (type_identifier) @type.definition)
(function_signature name: (identifier) @function.method)
(implementation_body
  (function_definition name: (identifier) @function.method))
(contract_body
  (function_definition name: (identifier) @function.method))
(contract_body
  (field_declaration name: (identifier) @variable.member))
(constant_definition name: (identifier) @constant)
(import_from_statement name: (identifier) @variable)
(dotted_name (identifier) @module)
(enum_definition name: (type_identifier) @type.definition)

; Literals

(integer) @number
(float) @number.float
[(true) (false)] @boolean
(none) @constant.builtin

(string) @string
(fstring) @string
(docstring) @string.documentation
(escape_sequence) @string.escape

(interpolation
  "{" @punctuation.special
  ":"? @punctuation.special
  "}" @punctuation.special)

(format_spec) @string.special

(comment) @comment @spell

; Keywords

"def" @keyword.function
"fn" @keyword.function
"property" @keyword.function
["record" "type" "enum" "contract" "module"] @keyword.type
"posting" @keyword
"private" @keyword.modifier
["import" "from"] @keyword.import
"implements" @keyword
"macro" @keyword
"extern" @keyword.modifier
(quote_start) @keyword
(form_declaration "on" @keyword)
"return" @keyword.return
["if" "elif" "else" "match" "case"] @keyword.conditional
(guard "if" @keyword.conditional)
["try" "except" "raise" "raises"] @keyword.exception
["as" "with" "yield" "lends"] @keyword
(conditional_expression ["if" "else"] @keyword.conditional.ternary)
(pass_statement) @keyword
["and" "or" "not" "is" "in"] @keyword.operator
(for_in_clause ["for" "in"] @keyword.repeat)

; Operators and punctuation

[
  "+" "-" "*" "/" "//" "%" "**" "&" "~"
  "==" "!=" "<" "<=" ">" ">="
  "=" "->" "=>" "|"
] @operator

["(" ")" "[" "]"] @punctuation.bracket
["," "." ":"] @punctuation.delimiter
