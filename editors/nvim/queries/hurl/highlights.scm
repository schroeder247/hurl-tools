; highlights.scm - Hurl syntax highlighting for Neovim
; Based on tree-sitter-hurl grammar

; HTTP Methods
(method) @keyword

; Comments
(comment) @comment

; Section types
(query_string_params_section) @type
(form_params_section) @type
(multipart_form_data_section) @type
(cookies_section) @type
(captures_section) @type
(asserts_section) @type
(options_section) @type
(basic_auth_section) @type

; Keys and Properties
(key_string) @property

; Strings
(value_string) @string
(quoted_string) @string
(json_string) @string
(oneline_string) @string
(multiline_string) @string
(oneline_base64) @string.special
(oneline_hex) @string.special
(oneline_file) @string.special.path
(filename) @string.special.path

; Variables
(variable_name) @variable
(expr) @variable
(template) @variable

; Status and Version
(status) @number
(version) @constant

; Boolean
(boolean) @boolean

; Numbers
(integer) @number
(float) @number.float
(json_number) @number

; JSON embedded
(json_object) @none
(json_array) @none

; Queries
(header_query) @function.builtin
(cookie_query) @function.builtin
(jsonpath_query) @function.builtin
(xpath_query) @function.builtin
(regex_query) @function.builtin
(variable_query) @function.builtin

; Filters
(filter) @function
(nth_filter) @function
(regex_filter) @function
(replace_filter) @function
(split_filter) @function
(xpath_filter) @function

; Predicates
(predicate) @keyword.operator
(equal_predicate) @keyword.operator
(not_equal_predicate) @keyword.operator
(greater_predicate) @keyword.operator
(greater_or_equal_predicate) @keyword.operator
(less_predicate) @keyword.operator
(less_or_equal_predicate) @keyword.operator
(contain_predicate) @keyword.operator
(include_predicate) @keyword.operator
(match_predicate) @keyword.operator
(start_with_predicate) @keyword.operator
(end_with_predicate) @keyword.operator

; Options
(variable_option) @constant.builtin
(ca_certificate_option) @constant.builtin
(compressed_option) @constant.builtin
(follow_redirect_option) @constant.builtin
(insecure_option) @constant.builtin
(max_redirs_option) @constant.builtin
(path_as_is_option) @constant.builtin
(proxy_option) @constant.builtin
(retry_option) @constant.builtin
(retry_interval_option) @constant.builtin
(retry_max_count_option) @constant.builtin
(verbose_option) @constant.builtin
(very_verbose_option) @constant.builtin

; Captures
(capture) @variable.parameter

; Punctuation
":" @punctuation.delimiter
"," @punctuation.delimiter
"[" @punctuation.bracket
"]" @punctuation.bracket
"{" @punctuation.bracket
"}" @punctuation.bracket
