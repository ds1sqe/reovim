#include <assert.h>
#include <stddef.h>
#include <string.h>
#include "pattern.h"

static void finds(const char *pattern, int lua, const char *text, int expected) {
    struct pattern compiled;
    unsigned budget = 1000000;
    assert(pattern_compile(&compiled, pattern, lua));
    assert(pattern_find(&compiled, (const unsigned char *)text,
                        strlen(text), &budget) == expected);
    assert(budget);
}

int main(void) {
    struct pattern p;
    unsigned budget = 10;
    finds("^[A-Z][A-Z%d_]*$", 1, "FOO_42", 1);
    finds("^[A-Z][A-Z%d_]*$", 1, "Foo_42", 0);
    finds("^[-][-](%s?)@", 1, "-- @param", 1);
    finds("^[-][-](%s?)@", 1, "--  @param", 0);
    finds("^/[*][*][^*].*[*]/$", 1, "/** doc\ncomment */", 1);
    finds("^/[*][*][^*].*[*]/$", 1, "/***/", 0);
    finds("^[%l_].*$", 1, "_private", 1);
    finds("^%u", 1, "Type", 1);
    finds("^%u", 1, "type", 0);
    finds("a.-b", 1, "zaa\nb", 1);
    finds("^a+$", 1, "", 0);
    finds("^a*$", 1, "", 1);
    finds("foo", 0, "café foo", 1);
    finds("\\v^[A-Z][A-Z0-9_]+$", 0, "UPPER_42", 1);
    finds("^[A-Z][A-Z0-9_]+$", 0, "xUPPER_42", 0);
    finds("^foo$", 0, "foo\n", 0);
    finds("/\\*!([a-zA-Z]+:)?re2c", 0, "/*!re2c */", 1);
    finds("/\\*!([a-zA-Z]+:)?re2c", 0, "/* prefix /*!CPP:re2c */", 1);
    finds("/\\*!([a-zA-Z]+:)?re2c", 0, "/*!cpp2:re2c */", 0);
    finds("/\\*!([a-zA-Z]+:)?re2c", 0, "/*!:re2c */", 0);
    finds("^(html|section|h[0-9]|header|title|head|body)$", 0, "section", 1);
    finds("^(html|section|h[0-9]|header|title|head|body)$", 0, "h9", 1);
    finds("^(html|section|h[0-9]|header|title|head|body)$", 0, "h10", 0);
    finds("^(html|section|h[0-9]|header|title|head|body)$", 0, "Body", 0);
    finds("^[^\\(]", 0, "'arg'", 1);
    finds("^[^\\(]", 0, "(arg)", 0);
    finds("^[^\\(]", 0, "", 0);
    assert(!pattern_compile(&p, "(abc)?", 0));
    assert(!pattern_compile(&p, "%b()", 1));
    assert(!pattern_compile(&p, "%f[%w]", 1));
    assert(!pattern_compile(&p, "(x)%1", 1));
    assert(!pattern_compile(&p, "[abc", 1));
    assert(!pattern_compile(&p, "()", 0));
    assert(!pattern_compile(&p, "a|b", 0));
    assert(!pattern_compile(&p, "\\mfoo", 0));
    assert(pattern_compile(&p, "^a*a*a*a*a*b$", 1));
    assert(!pattern_find(&p, (const unsigned char *)"aaaaaaaaaaaaa", 13,
                         &budget));
    assert(!budget);
    return 0;
}
