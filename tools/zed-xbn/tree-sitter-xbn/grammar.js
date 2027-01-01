// A syntax-highlighting grammar. The compiler remains the source of validation.
// Keep the tokens aligned with crates/syntax/src/{lexer,parser}.rs.
module.exports = grammar({
  name: 'xbn',

  extras: $ => [/[ \t\r\n\f\v]+/, $.line_comment, $.block_comment],
  word: $ => $.identifier,

  rules: {
    source_file: $ => repeat($._item),

    _item: $ => choice($._field_item, ':'),
    _field_item: $ => choice(
      $.function_header, $.type_header, $.import_header, $.constant_header,
      $.keyword, $.builtin_type, $.boolean, $.null,
      $.identifier, $.number, $.operator,
      $.string, $.bytes, $.raw_string, $.interpolated_string,
      $.parenthesized, $.bracketed, $.braced, ',', '.',
    ),

    function_header: $ => prec(1, seq('func', alias($.identifier, $.function_name))),
    type_header: $ => prec(1, seq(choice('struct', 'enum', 'alias'), alias($.identifier, $.type_name))),
    import_header: $ => prec.right(1, seq(
      'import', token.immediate(/[ \t]+/),
      choice(
        $.import_group,
        seq($.import_module, repeat(seq(',', $.import_module))),
      ),
    )),
    import_group: $ => seq('(', $.import_module,
      repeat(seq(',', $.import_module)), optional(','), ')'),
    import_module: $ => prec.right(seq(
      choice(
        alias($.identifier, $.module_name),
        seq('.', alias(token.immediate(/[A-Za-z_][A-Za-z0-9_]*/), $.module_name)),
      ),
      optional($.import_members),
    )),
    import_members: $ => seq('[', choice(
      '*',
      seq(alias($.identifier, $.import_name),
        repeat(seq(',', alias($.identifier, $.import_name))), optional(',')),
    ), ']'),
    constant_header: $ => prec(1, seq('const', alias($.identifier, $.constant_name))),

    keyword: _ => choice(
      'func', 'struct', 'enum', 'alias', 'import', 'const', 'let', 'pub',
      'endfunc', 'endstruct', 'endenum', 'return', 'yield', 'try', 'catch',
      'finally', 'endtry', 'with', 'endwith', 'throw', 'if', 'then', 'else', 'elseif',
      'endif', 'while', 'endwhile', 'for', 'to', 'in', 'step', 'next', 'break', 'continue',
      'switch', 'case', 'endswitch', 'print',
    ),
    builtin_type: _ => choice('int', 'float', 'bool', 'byte', 'str', 'bytes', 'dict', 'set', 'stream'),
    boolean: _ => choice('true', 'false'),
    null: _ => 'null',
    identifier: _ => /[A-Za-z_][A-Za-z0-9_]*/,
    number: _ => /[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?/,
    operator: _ => choice(
      'not', 'and', 'or', '**', '//', '<<', '>>', '==', '!=', '<=', '>=',
      '??', '->', '+=', '-=', '*=', '/=', '=', '+', '-', '*', '/', '%', '~',
      '&', '|', '^', '<', '>', '?',
    ),

    parenthesized: $ => seq('(', repeat($._item), ')'),
    bracketed: $ => seq('[', repeat($._item), ']'),
    braced: $ => seq('{', repeat($._item), '}'),

    line_comment: _ => token(seq("'", /[^\r\n]*/)),
    block_comment: _ => token(seq('/*', /[^*]*\*+([^/*][^*]*\*+)*/, '/')),

    string: $ => seq(
      '"',
      repeat(choice($.string_content, $.escape_sequence, $.invalid_escape)),
      token.immediate('"'),
    ),
    string_content: _ => token.immediate(prec(1, /[^"\\\r\n]+/)),
    escape_sequence: _ => token.immediate(prec(2, /\\([nrt"\\]|u\{[0-9A-Fa-f]{1,6}\})/)),
    invalid_escape: _ => token.immediate(prec(1, /\\[^\r\n]/)),

    bytes: $ => seq(
      'b"',
      repeat(choice($.string_content, alias($.byte_escape, $.escape_sequence), $.invalid_escape)),
      token.immediate('"'),
    ),
    byte_escape: _ => token.immediate(prec(2, /\\([nrt"\\]|x[0-9A-Fa-f]{2})/)),
    raw_string: _ => token(prec(2, /"""([^"]|"[^"]|""[^"])*"""/)),

    interpolated_string: $ => seq(
      'f"',
      repeat(choice(
        $.interpolated_content, $.escape_sequence, $.invalid_escape,
        $.escaped_brace, $.interpolation,
      )),
      token.immediate('"'),
    ),
    interpolated_content: _ => token.immediate(prec(1, /[^"\\{}\r\n]+/)),
    escaped_brace: _ => token.immediate(prec(2, choice('{{', '}}'))),
    interpolation: $ => seq(
      '{', repeat($._field_item), optional($.format_specifier), '}',
    ),
    format_specifier: $ => seq(':', optional($.format_content)),
    format_content: _ => token.immediate(/[^}\r\n]+/),
  },
});
