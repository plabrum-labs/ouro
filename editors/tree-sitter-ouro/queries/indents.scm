; Indentation queries, read by `require('ouro').indentexpr()` in
; editors/nvim/lua/ouro/init.lua. Capture names follow nvim-treesitter:
;
; @indent.begin   Lines inside this node, after its first line, are indented
;                 one level deeper than the line the node starts on.
; @indent.branch  A line starting with this node lines up with the start of
;                 the enclosing @indent.begin node (`elif`, `else`, closing
;                 brackets).
; @indent.dedent  After a line that ends this statement, the next line is
;                 dedented one level (nothing follows `return` in a block).

[
  (function_definition)
  (form_declaration)
  (macro_definition)
  (quote_block)
  (model_declaration)
  (record_definition)
  (enum_definition)
  (contract_definition)
  (module_definition)
  (posting_definition)
  (implementation_definition)
  (match_statement)
  (case_clause)
  (except_clause)
  (try_statement)
  (with_statement)
  (except_arm)
  (property_definition)
  (if_statement)
  (elif_clause)
  (else_clause)
  (parameters)
  (form_parameters)
  (argument_list)
  (import_from_statement)
  (parenthesized_expression)
  (list)
  (tuple)
  (list_comprehension)
  (dictionary)
  (dictionary_comprehension)
  (type_arguments)
  (type_parameters)
  (pattern_arguments)
  (case_fields)
  (list_pattern)
  (tuple_pattern)
  (subscript)
] @indent.begin

[
  (elif_clause)
  (else_clause)
  (except_arm)
  ")"
  "]"
] @indent.branch

[
  (return_statement)
  (raise_statement)
  (pass_statement)
] @indent.dedent
