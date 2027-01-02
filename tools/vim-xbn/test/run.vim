" Run from any directory; no compiler, Node.js or user vimrc is needed.
set nocompatible
set encoding=utf-8
set nomore
let s:plugin = fnamemodify(expand('<sfile>:p'), ':h:h')
let s:repo = fnamemodify(s:plugin, ':h:h')
execute 'set runtimepath^=' . fnameescape(s:plugin)
filetype on
syntax on
let s:saved_global = [&g:iskeyword, &g:shiftwidth, &g:expandtab, &g:foldmethod]

function! s:Open(lines) abort
  enew!
  call setline(1, a:lines)
  setfiletype xbn
endfunction

function! s:Group(line, needle, expected, ...) abort
  let start = a:0 ? a:1 : 0
  let col = stridx(getline(a:line), a:needle, start) + 1
  call assert_true(col > 0, 'Missing ' . a:needle)
  call assert_equal(a:expected, synIDattr(synID(a:line, col, 1), 'name'),
        \ printf('%d:%d %s', a:line, col, a:needle))
endfunction

try
  call s:Open(['import .sample', 'import string', 'import.sample', 'import. sample', 'import . sample'])
  call s:Group(1, 'import', 'xbnDeclaration')
  call s:Group(2, 'import', 'xbnDeclaration')
  for line in [3, 4, 5]
    call s:Group(line, 'import', 'xbnDeclaration')
  endfor
  call s:Open(['import math[sqrt, PI], .local[Cell]', 'import (', '  string,', '  http [*],', '  .helpers [', '    greet,', '    make,', '  ],', ')', 'let ok = true'])
  call s:Group(1, 'math', 'xbnImportModule')
  call s:Group(1, 'sqrt', 'xbnImportName')
  call s:Group(1, 'local', 'xbnImportModule')
  call s:Group(1, 'Cell', 'xbnImportName')
  call s:Group(3, 'string', 'xbnImportModule')
  call s:Group(4, 'http', 'xbnImportModule')
  call s:Group(4, '*', 'xbnOperator')
  call s:Group(5, 'helpers', 'xbnImportModule')
  call s:Group(6, 'greet', 'xbnImportName')
  call s:Group(7, 'make', 'xbnImportName')
  call s:Group(10, 'let', 'xbnDeclaration')
  call s:Group(10, 'true', 'xbnBoolean')
  enew!
  " BufRead and BufNewFile, including names containing spaces.
  execute 'edit ' . fnameescape(s:plugin . '/test/fixtures/highlights.xbn')
  call assert_equal('xbn', &filetype)
  call assert_equal('xbn', &syntax)
  call s:Group(1, 'pub', 'xbnDeclaration')
  call s:Group(1, 'identity', 'xbnDeclaredFunction')
  call s:Group(2, 'Box', 'xbnDeclaredType')
  call s:Group(3, 'Color', 'xbnDeclaredType')
  call s:Group(3, '1', 'xbnNumber')
  call s:Group(4, 'Handler', 'xbnDeclaredType')
  for word in ['dict', 'str', 'stream', 'bytes']
    call s:Group(5, word, 'xbnType')
  endfor
  call s:Group(6, '//', 'xbnOperator')
  call s:Group(6, '2', 'xbnNumber')
  call s:Group(6, '日本語', 'xbnLineComment')
  call s:Group(7, 'inner', 'xbnBlockComment')
  call s:Group(8, 'still', 'xbnBlockComment')
  call s:Group(8, 'print', 'xbnBuiltin')
  for word in ["'", '/*', '//']
    call s:Group(9, word, 'xbnString')
  endfor
  for word in ['\n', '\r', '\t', '\"', '\\', '\u{1F600}']
    call s:Group(9, word, 'xbnEscape')
  endfor
  call s:Group(9, '\xFF', 'xbnInvalidEscape')
  for word in ['\x00', '\xFF', '\n']
    call s:Group(10, word, 'xbnByteEscape')
  endfor
  call s:Group(10, '\u{41}', 'xbnInvalidEscape')
  call s:Group(11, '{{', 'xbnEscapedBrace')
  call s:Group(11, '}}', 'xbnEscapedBrace')
  call s:Group(11, 'literal', 'xbnInterpolatedString')
  call s:Group(11, '\u{1F600}', 'xbnEscape')
  for word in ['len', 'get']
    call s:Group(11, word, 'xbnBuiltin')
  endfor
  call s:Group(11, 'abc', 'xbnString')
  for word in ['2', '3']
    call s:Group(11, word, 'xbnNumber')
  endfor
  for word in [':04d', ':.2f']
    call s:Group(11, word, 'xbnFormat')
  endfor
  call s:Group(11, 'end', 'xbnInterpolatedString')
  call s:Group(11, 'value', 'xbnInterpolation')
  call assert_true(index(map(synstack(11, stridx(getline(11), '3') + 1),
        \ 'synIDattr(v:val, "name")'), 'xbnInterpolation') >= 0)
  for word in ["'", '/*', '\n', '{value}', 'quote']
    call s:Group(13, word, 'xbnRawString')
  endfor
  call s:Group(14, '+', 'xbnOperator')
  call s:Group(14, 'done', 'xbnString')
  call s:Group(15, 'print', 'xbnBuiltin')
  call s:Group(16, 'len', 'xbnBuiltin')
  call s:Group(16, 'len', 'xbnFunction', 4)
  call s:Group(16, 'len', 'xbnFunction', 22)
  call s:Group(16, 'custom', 'xbnFunction')
  call s:Group(16, 'is_closed', 'xbnBuiltin')
  for word in ['identity', 'Box', 'apply']
    call s:Group(17, word, 'xbnFunction')
  endfor
  call s:Group(18, '5', 'xbnNumber')
  call s:Group(18, 'array', 'xbnFunction')
  call s:Group(18, 'ok', 'xbnBytes')
  call s:Group(18, ':04d', 'xbnFormat')
  call s:Group(18, 'tail', 'xbnInterpolatedString')
  call s:Open(['func len(value: int)', 'enum Error = 7'])
  call s:Group(1, 'len', 'xbnDeclaredFunction')
  call s:Group(2, 'Error', 'xbnDeclaredType')

  " Every plugin group delegates its color to a standard Vim group.
  for [group, target] in items({
        \ 'Statement': 'Statement', 'Declaration': 'Statement', 'Type': 'Type',
        \ 'DeclaredType': 'Type', 'ImportModule': 'Type', 'ImportName': 'Identifier', 'Exception': 'Type', 'Function': 'Function',
        \ 'DeclaredFunction': 'Function', 'Builtin': 'Function', 'Boolean': 'Boolean',
        \ 'Null': 'Constant', 'Number': 'Number', 'Operator': 'Operator',
        \ 'Delimiter': 'Delimiter', 'LineComment': 'Comment', 'BlockComment': 'Comment',
        \ 'String': 'String', 'Bytes': 'String', 'InterpolatedString': 'String',
        \ 'RawString': 'String', 'Escape': 'SpecialChar', 'ByteEscape': 'SpecialChar',
        \ 'EscapedBrace': 'SpecialChar', 'InvalidEscape': 'Error',
        \ 'Interpolation': 'Normal', 'InterpolationDelimiter': 'Delimiter', 'Format': 'Special'})
    call assert_match('links to ' . target, execute('highlight xbn' . group))
  endfor

  " Keep vocabulary coverage tied to the compiler's current keyword list.
  for line in readfile(s:repo . '/crates/syntax/src/lexer.rs')
    let word = matchstr(line, '^        "\zs[a-z]\+\ze" => Kind::')
    if empty(word) | continue | endif
    call s:Open([word, toupper(word), word . '_value', 'prefix_' . word, '1' . word])
    call assert_match('^xbn', synIDattr(synID(1, 1, 1), 'name'), word)
    for lnum in range(2, 5)
      call s:Group(lnum, getline(lnum), '')
    endfor
  endfor
  for word in ['0', '42', '9223372036854775808', '3.14', '1e3', '1.5E-3', '2e+4']
    call s:Open([word])
    call s:Group(1, word, 'xbnNumber')
  endfor
  for word in ['+', '-', '*', '/', '//', '%', '**', '~', '&', '|', '^', '<<', '>>', '=', '+=', '-=', '*=', '/=', '==', '!=', '<', '<=', '>', '>=', '??', '?', '->', 'not', 'and', 'or']
    call s:Open([word])
    call s:Group(1, word, 'xbnOperator')
  endfor
  for word in ['Error', 'FileError', 'NetworkError', 'ProcessError', 'ValueError', 'IndexError', 'KeyError', 'ZeroDivisionError', 'OverflowError', 'EOFError', 'AssertionError', 'TimeoutError', 'ResourceLimitError']
    call s:Open([word])
    call s:Group(1, word, 'xbnException')
  endfor
  for word in ['print', 'input', 'read_line', 'format', 'len', 'array', 'copy', 'append', 'remove_at', 'slice', 'encode', 'decode', 'get', 'contains', 'remove', 'keys', 'values', 'add', 'union', 'intersection', 'is_closed']
    call s:Open([word . '(value)'])
    call s:Group(1, word, 'xbnBuiltin')
  endfor

  " Broken single-line regions must recover even with nested, unclosed code.
  for text in ['"open', 'b"open', 'f"open', 'f"{value', '"escaped\', 'b"escaped\', 'f"escaped\', 'f"{get({"x": 2', 'f"{f"{value']
    call s:Open([text, 'let ok = true'])
    call s:Group(2, 'let', 'xbnDeclaration')
    call s:Group(2, 'true', 'xbnBoolean')
  endfor

  " Query a distant line first, as after a jump into a long region.
  for [opening, closing, group] in [['"""', '"""', 'xbnRawString'], ['/*', '*/', 'xbnBlockComment']]
    call s:Open([opening] + repeat(['日本語 \n {value}'], 350) + [closing, 'let ok = true'])
    call cursor(300, 1)
    normal! zt
    call s:Group(300, '日本語', group)
    call s:Group(353, 'let', 'xbnDeclaration')
  endfor

  " Single-line interpolation also bounds comments and raw strings.
  for text in ['f"{ /* open', 'f"{ """open']
    call s:Open([text, 'let ok = true'])
    call s:Group(2, 'let', 'xbnDeclaration')
  endfor

  " Read the same fixture as a real CRLF file, preserving Japanese text.
  let temp = tempname() . '.xbn'
  call writefile(map(readfile(s:plugin . '/test/fixtures/highlights.xbn'), 'v:val . "\r"'), temp, 'b')
  execute 'edit! ' . fnameescape(temp)
  call assert_equal('dos', &fileformat)
  call s:Group(6, '日本語', 'xbnLineComment')
  call s:Group(11, 'end', 'xbnInterpolatedString')
  call delete(temp)

  " Every existing example must return to code after its last line.
  for path in glob(s:repo . '/examples/*.xbn', 0, 1)
    execute 'edit! ' . fnameescape(path)
    call assert_equal('xbn', &filetype, path)
    call append('$', 'let vim_test_sentinel = true')
    call s:Group(line('$'), 'let', 'xbnDeclaration')
    call s:Group(line('$'), 'true', 'xbnBoolean')
  endfor

  let temp = tempname() . ' new.xbn'
  execute 'edit! ' . fnameescape(temp)
  call assert_equal('xbn', &filetype)
  setlocal filetype=python
  doautocmd BufRead
  doautocmd BufNewFile
  call assert_equal('python', &filetype)

  " No editing options or highlights belonging to the user are overwritten.
  enew!
  setlocal bufhidden=hide iskeyword=@,48-57,_,192-255,- shiftwidth=7 expandtab foldmethod=manual
  let other = bufnr('%')
  let before = [&l:iskeyword, &l:shiftwidth, &l:expandtab, &l:foldmethod]
  highlight xbnNumber ctermfg=123
  let custom = execute('highlight xbnNumber')
  highlight Number ctermfg=124
  let theme = execute('highlight Number')
  new
  setlocal iskeyword=@,48-57,_,192-255,- shiftwidth=7 expandtab foldmethod=manual
  call setline(1, '42')
  setfiletype xbn
  call assert_equal(before, [&l:iskeyword, &l:shiftwidth, &l:expandtab, &l:foldmethod])
  let definitions = execute('syntax list')
  execute 'source ' . fnameescape(s:plugin . '/syntax/xbn.vim')
  call assert_equal(definitions, execute('syntax list'))
  execute 'source ' . fnameescape(s:plugin . '/ftdetect/xbn.vim')
  execute 'source ' . fnameescape(s:plugin . '/ftdetect/xbn.vim')
  call assert_equal(custom, execute('highlight xbnNumber'))
  call assert_equal(theme, execute('highlight Number'))
  call assert_equal(s:saved_global, [&g:iskeyword, &g:shiftwidth, &g:expandtab, &g:foldmethod])
  call assert_equal(before[0], getbufvar(other, '&iskeyword'))
  call assert_equal(before[1], getbufvar(other, '&shiftwidth'))
  let b:current_syntax = 'user_syntax'
  let definitions = execute('syntax list')
  execute 'source ' . fnameescape(s:plugin . '/syntax/xbn.vim')
  call assert_equal('user_syntax', b:current_syntax)
  call assert_equal(definitions, execute('syntax list'))
  unlet b:current_syntax
  execute 'source ' . fnameescape(s:plugin . '/syntax/xbn.vim')
  call assert_equal(custom, execute('highlight xbnNumber'))
  call assert_equal(theme, execute('highlight Number'))
catch
  call add(v:errors, v:exception . ' at ' . v:throwpoint)
endtry

if !empty(v:errors)
  for error in v:errors
    echomsg error
  endfor
  cquit
endif
echomsg 'XBN Vim syntax tests passed'
qa!
