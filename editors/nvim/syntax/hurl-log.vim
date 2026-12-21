" The run log (:Hurl log): colors for what Hurl and the hook scripts print as it streams
" in. The plugin's own lines (run headers, results) are colored with extmarks. Groups
" link to the plugin's HurlLog* groups (`:help hurl-highlights`), so restyle those.
if exists("b:current_syntax")
  finish
endif

syn case match

syn match hurllogsynError "^\s*error\ze:" nextgroup=hurllogsynErrorText
syn match hurllogsynErrorText ":.*$" contained
syn match hurllogsynWarning "^\s*warning:.*$"
syn match hurllogsynNote "^note:" nextgroup=hurllogsynNoteLink skipwhite
syn match hurllogsynNoteLink "\S\+:\d\+" contained
syn match hurllogsynArrow "-->" nextgroup=hurllogsynLink skipwhite
syn match hurllogsynLink "\S\+:\d\+\%(:\d\+\)\?" contained
syn match hurllogsynGutter "^\s*\d*\s*|" nextgroup=hurllogsynCaret skipwhite
syn match hurllogsynCaret "\^\+.*$" contained
syn match hurllogsynScript "^\[\S\+ \%(log\|info\|debug\)\]"
syn match hurllogsynScriptWarn "^\[\S\+ warn\]"
syn match hurllogsynScriptError "^\[\S\+ error\]"
syn match hurllogsynVerbose "^\*.*$"

hi def link hurllogsynError HurlLogError
hi def link hurllogsynErrorText HurlLogError
hi def link hurllogsynWarning HurlWarn
hi def link hurllogsynNote HurlLogNote
hi def link hurllogsynNoteLink HurlLogLink
hi def link hurllogsynArrow HurlLogGutter
hi def link hurllogsynLink HurlLogLink
hi def link hurllogsynGutter HurlLogGutter
hi def link hurllogsynCaret HurlLogError
hi def link hurllogsynScript HurlLogScript
hi def link hurllogsynScriptWarn HurlWarn
hi def link hurllogsynScriptError HurlLogError
hi def link hurllogsynVerbose HurlMuted

let b:current_syntax = "hurl-log"
