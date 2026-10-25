(atx_heading) @heading

((atx_heading
  [
    (atx_h1_marker)
    (atx_h2_marker)
    (atx_h3_marker)
    (atx_h4_marker)
    (atx_h5_marker)
    (atx_h6_marker)
  ] @marker)
  (#offset! @marker 0 0 0 1))

(fenced_code_block) @fence
(fenced_code_block_delimiter) @marker

(block_quote) @quote
(block_quote_marker) @marker
((block_continuation) @marker
  (#has-ancestor? @marker block_quote))

; Preserve the rule look when a preceding paragraph makes --- a setext line.
[
  (thematic_break)
  (setext_h2_underline)
] @rule

[
  (list_marker_plus)
  (list_marker_minus)
  (list_marker_star)
  (list_marker_dot)
  (list_marker_parenthesis)
] @list.marker
