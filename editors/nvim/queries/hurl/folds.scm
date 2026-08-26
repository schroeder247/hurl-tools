; folds.scm - Folding rules for Hurl files

; Fold each HTTP entry (request/response pair)
(entry) @fold

; Fold sections
(query_string_params_section) @fold
(form_params_section) @fold
(multipart_form_data_section) @fold
(cookies_section) @fold
(captures_section) @fold
(asserts_section) @fold
(options_section) @fold
(basic_auth_section) @fold

; Fold multiline strings
(multiline_string) @fold

; Fold JSON objects and arrays
(json_object) @fold
(json_array) @fold
