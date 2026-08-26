; indents.scm - Indentation rules for Hurl files

; Indent after opening brackets
[
  "["
  "{"
] @indent.begin

; Dedent on closing brackets
[
  "]"
  "}"
] @indent.end @indent.branch

; Sections mark new indent level
(query_string_params_section) @indent.begin
(form_params_section) @indent.begin
(multipart_form_data_section) @indent.begin
(cookies_section) @indent.begin
(captures_section) @indent.begin
(asserts_section) @indent.begin
(options_section) @indent.begin
(basic_auth_section) @indent.begin
