(identifier) @variable
(function_name) @function
(type_name) @type
; Anchor names so a recovery ERROR cannot make a malformed import valid.
(import_header . (import_module . (module_name) @type))
(import_header . [(line_comment) (block_comment)]+ . (import_module . (module_name) @type))
(import_header "," . (import_module . (module_name) @type))
(import_header "," . [(line_comment) (block_comment)]+ . (import_module . (module_name) @type))
(import_group . (import_module . (module_name) @type))
(import_group . [(line_comment) (block_comment)]+ . (import_module . (module_name) @type))
(import_group "," . (import_module . (module_name) @type))
(import_group "," . [(line_comment) (block_comment)]+ . (import_module . (module_name) @type))
(import_name) @variable
(import_members "*" @operator)
(constant_name) @constant

(keyword) @keyword
["func" "struct" "enum" "alias" "import" "const"] @keyword
(builtin_type) @type.builtin
(boolean) @boolean
(null) @constant.builtin
(number) @number
(operator) @operator

; Calls can have an explicit list of type arguments, including nested types.
((identifier) @function . (parenthesized))
((identifier) @function . (bracketed) . (parenthesized))
((builtin_type) @function . (parenthesized))

((identifier) @function
  (#any-of? @function "input" "read_line" "format" "len" "array" "copy"
    "append" "remove_at" "slice" "encode" "decode" "get" "contains"
    "remove" "keys" "values" "add" "union" "intersection" "is_closed"))
((keyword) @function (#eq? @function "print"))
((identifier) @type.builtin
  (#any-of? @type.builtin "Error" "FileError" "NetworkError" "ProcessError"
    "ValueError" "IndexError" "KeyError" "ZeroDivisionError" "OverflowError"
    "EOFError" "AssertionError" "TimeoutError" "ResourceLimitError"))

(line_comment) @comment
(block_comment) @comment
(raw_string) @string
(string_content) @string
(interpolated_content) @string
["\"" "b\"" "f\""] @string
(escape_sequence) @string.escape
(escaped_brace) @string.escape
(invalid_escape) @string.escape
(format_specifier) @string.special

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
["," "." ":"] @punctuation.delimiter
(interpolation ["{" "}"] @punctuation.special)
