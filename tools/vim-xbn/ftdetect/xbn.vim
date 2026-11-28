" setfiletype preserves a file type already chosen by the user.
augroup xbn_filetype
  autocmd!
  autocmd BufRead,BufNewFile *.xbn if empty(&l:filetype) | setfiletype xbn | endif
augroup END
