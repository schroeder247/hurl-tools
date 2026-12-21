" Hurl files: colors from the first moment, with no parser and before the language server
" starts. The server's semantic tokens (and nvim-treesitter's Hurl parser, when installed)
" paint over these once they arrive.
if exists("b:current_syntax")
  finish
endif

syn case match

syn match hurlComment "#.*$" contains=hurlHook,@Spell
syn match hurlHook "@\%(before\|after\|onError\|name\)\>" contained

syn match hurlMethod "^\s*\zs[A-Z]\+\ze\s\+\S" nextgroup=hurlUrl skipwhite
syn match hurlUrl "\S\+" contained contains=hurlVariable

syn match hurlVersion "^\s*\zsHTTP\%(/[0-9.]\+\)\?\ze\s" nextgroup=hurlStatus skipwhite
syn match hurlStatus "\%([0-9]\{3}\|\*\)" contained

syn match hurlSectionHeader "^\s*\zs\[[A-Za-z]\+\]"

syn match hurlKey "^\s*\zs[A-Za-z0-9_.!#$%&'*+^`|~-]\+\ze\s*:" nextgroup=hurlColon
syn match hurlColon ":" contained

syn keyword hurlQuery status version url header certificate cookie body bytes xpath jsonpath regex variable duration sha256 md5 redirects ip
syn match hurlPredicate "\<contains\>"
syn keyword hurlPredicate startsWith endsWith matches exists isBoolean isCollection isDate isEmpty isFloat isInteger isIpv4 isIpv6 isIsoDate isList isNumber isObject isString isUuid includes not
syn match hurlOperator "\%(==\|!=\|>=\|<=\|>\|<\)"

syn match hurlNumber "\<-\?[0-9]\+\%(\.[0-9]\+\)\?\>"
syn keyword hurlBoolean true false null

syn region hurlString start=+"+ skip=+\\.+ end=+"+ oneline contains=hurlVariable
syn region hurlRaw start=+```+ end=+```+ contains=hurlVariable
syn region hurlVariable matchgroup=hurlDelimiter start="{{" end="}}" oneline containedin=hurlString,hurlUrl

syn match hurlFilePath "\<file,[^;]*;"

hi def link hurlComment Comment
hi def link hurlHook PreProc
hi def link hurlMethod Function
hi def link hurlUrl Underlined
hi def link hurlVersion Function
hi def link hurlStatus Special
hi def link hurlSectionHeader Title
hi def link hurlKey Identifier
hi def link hurlColon Delimiter
hi def link hurlQuery Function
hi def link hurlPredicate Operator
hi def link hurlOperator Operator
hi def link hurlNumber Number
hi def link hurlBoolean Boolean
hi def link hurlString String
hi def link hurlRaw String
hi def link hurlVariable Special
hi def link hurlDelimiter Delimiter
hi def link hurlFilePath String

let b:current_syntax = "hurl"
