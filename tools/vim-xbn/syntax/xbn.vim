" XBN lexical highlighting for Vim 9.1 (+syntax).
if exists('b:current_syntax')
  finish
endif

syntax case match
" Use the language's ASCII boundaries without changing the editing option.
syntax iskeyword a-z,A-Z,48-57,_

syntax match xbnFunction /\<[A-Za-z_][A-Za-z0-9_]*\>\ze\s*\%(\[[A-Za-z0-9_.,?\[\]() >-]*\]\s*\)\?(/
syntax match xbnBuiltin /\%([A-Za-z0-9_.]\s*\)\@<!\<\%(input\|read_line\|format\|len\|array\|copy\|append\|remove_at\|slice\|encode\|decode\|get\|contains\|remove\|keys\|values\|add\|union\|intersection\|is_closed\)\>\ze\s*(/
syntax keyword xbnStatement endfunc endstruct endenum return yield try catch finally endtry with endwith throw if then else elseif endif while endwhile for to in step next break continue switch case endswitch
syntax keyword xbnDeclaration let const pub
syntax match xbnDeclaration /\<import\>/
syntax keyword xbnDeclaration func nextgroup=xbnDeclaredFunction skipwhite
syntax keyword xbnDeclaration struct enum alias nextgroup=xbnDeclaredType skipwhite
syntax match xbnDeclaredFunction /[A-Za-z_][A-Za-z0-9_]*/ contained
syntax match xbnDeclaredType /[A-Za-z_][A-Za-z0-9_]*/ contained
syntax keyword xbnBuiltin print
syntax keyword xbnType int float bool byte str bytes dict set stream
syntax keyword xbnException Error FileError NetworkError ProcessError ValueError IndexError KeyError ZeroDivisionError OverflowError EOFError AssertionError TimeoutError ResourceLimitError
syntax keyword xbnBoolean true false
syntax keyword xbnNull null
syntax keyword xbnOperator not and or
syntax match xbnNumber /\%([A-Za-z0-9_]\)\@<![0-9]\+\%(\.[0-9]\+\)\?\%([eE][+-]\?[0-9]\+\)\?\%([A-Za-z0-9_]\)\@!/
syntax match xbnOperator /\*\*\|\/\/\|<<\|>>\|==\|!=\|<=\|>=\|??\|->\|[+*\/-]=\|[=+*\/%~&|^<>?-]/
syntax match xbnDelimiter /[()[\]{},.:]/

" Imports have a lightweight lexical region. Nested lists can span lines.
syntax region xbnImport matchgroup=xbnDeclaration start=/^\s*\zsimport\>\s\+\ze\%(\.\?[A-Za-z_]\|(\)/ end=/$/ transparent contains=xbnImportModule,xbnImportGroup,xbnImportMembers,xbnLineComment,xbnBlockComment,xbnDelimiter
syntax region xbnImportGroup matchgroup=xbnDelimiter start=/(/ end=/)/ contained transparent contains=xbnImportModule,xbnImportMembers,xbnLineComment,xbnBlockComment,xbnDelimiter
syntax region xbnImportMembers matchgroup=xbnDelimiter start=/\[/ end=/\]/ contained transparent contains=xbnImportName,xbnOperator,xbnLineComment,xbnBlockComment,xbnDelimiter
syntax match xbnImportModule /\.\?[A-Za-z_][A-Za-z0-9_]*/ contained
syntax match xbnImportName /[A-Za-z_][A-Za-z0-9_]*/ contained

syntax match xbnLineComment excludenl /'.*$/
syntax region xbnBlockComment start=+/\*+ end=+\*/+

" Invalid escapes are matched first so valid forms take precedence.
syntax match xbnInvalidEscape /\\./ contained
syntax match xbnEscape /\\\%([nrt"\\]\|u{[0-9A-Fa-f]\{1,6}}\)/ contained
syntax match xbnByteEscape /\\\%([nrt"\\]\|x[0-9A-Fa-f]\{2}\)/ contained
syntax region xbnString start=+"+ skip=+\\.+ end=+"+ excludenl end=+$+ oneline contains=xbnEscape,xbnInvalidEscape
syntax region xbnBytes start=+\%([A-Za-z0-9_]\)\@<!b"+ skip=+\\.+ end=+"+ excludenl end=+$+ oneline contains=xbnByteEscape,xbnInvalidEscape
syntax region xbnInterpolatedString start=+\%([A-Za-z0-9_]\)\@<!f"+ skip=+\\.+ end=+"+ excludenl end=+$+ oneline contains=xbnEscape,xbnInvalidEscape,xbnEscapedBrace,xbnInterpolation
" Defined last so triple quotes win over an ordinary string opener.
syntax region xbnRawString start=+"""+ end=+"""+

" An interpolation field cannot continue onto the next line, even if broken.
syntax region xbnBlockComment start=+/\*+ end=+\*/+ excludenl end=+$+ oneline contained
syntax region xbnRawString start=+"""+ end=+"""+ excludenl end=+$+ oneline contained

syntax cluster xbnCode contains=xbnFunction,xbnBuiltin,xbnStatement,xbnDeclaration,xbnType,xbnException,xbnBoolean,xbnNull,xbnOperator,xbnNumber,xbnDelimiter,xbnLineComment,xbnBlockComment,xbnString,xbnBytes,xbnInterpolatedString,xbnRawString,xbnBraces,xbnParens,xbnBrackets
syntax region xbnInterpolation matchgroup=xbnInterpolationDelimiter start=+{+ end=+}+ excludenl end=+$+ oneline contained contains=@xbnCode,xbnFormat
" Nested containers shield dictionary colons and closing braces from the field.
syntax region xbnBraces matchgroup=xbnDelimiter start=+{+ end=+}+ excludenl end=+$+ oneline contained transparent contains=@xbnCode
syntax region xbnParens matchgroup=xbnDelimiter start=+(+ end=+)+ excludenl end=+$+ oneline contained transparent contains=@xbnCode
syntax region xbnBrackets matchgroup=xbnDelimiter start=+\[+ end=+\]+ excludenl end=+$+ oneline contained transparent contains=@xbnCode
syntax match xbnEscapedBrace /{{\|}}/ contained
syntax match xbnFormat /:[^}\r\n]*/ contained

" Correct state even when the first displayed line is inside a long region.
syntax sync fromstart

highlight default link xbnStatement Statement
highlight default link xbnDeclaration Statement
highlight default link xbnType Type
highlight default link xbnDeclaredType Type
highlight default link xbnImportModule Type
highlight default link xbnImportName Identifier
highlight default link xbnException Type
highlight default link xbnFunction Function
highlight default link xbnDeclaredFunction Function
highlight default link xbnBuiltin Function
highlight default link xbnBoolean Boolean
highlight default link xbnNull Constant
highlight default link xbnNumber Number
highlight default link xbnOperator Operator
highlight default link xbnDelimiter Delimiter
highlight default link xbnLineComment Comment
highlight default link xbnBlockComment Comment
highlight default link xbnString String
highlight default link xbnBytes String
highlight default link xbnInterpolatedString String
highlight default link xbnRawString String
highlight default link xbnEscape SpecialChar
highlight default link xbnByteEscape SpecialChar
highlight default link xbnEscapedBrace SpecialChar
highlight default link xbnInvalidEscape Error
highlight default link xbnInterpolation Normal
highlight default link xbnInterpolationDelimiter Delimiter
highlight default link xbnFormat Special

let b:current_syntax = 'xbn'
