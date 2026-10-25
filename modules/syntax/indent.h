#ifndef SYNTAX_INDENT_H
#define SYNTAX_INDENT_H

/* Query facts for the two bounded ancestor chains used by one indent read. */
enum indent_kind { IND_AUTO, IND_BEGIN, IND_END, IND_DEDENT, IND_BRANCH,
                   IND_IGNORE, IND_ALIGN, IND_ZERO, IND_KINDS };
enum { IND_IMMEDIATE = 1, IND_SAME_LINE = 2, IND_AVOID_LAST = 4,
       IND_DEPTH = 256, IND_NODES = 2 * IND_DEPTH };
struct indent_metadata {
    const char *open, *close;
    int increment;
    unsigned flags;
};
struct indent_node {
    TSNode node, child;
    unsigned kinds, begin;
    uint16_t patterns[IND_KINDS], child_pattern;
    struct indent_metadata align, child_align;
};
rv_reply indent_read(struct view *, const rv_calls *, uint64_t, uint32_t,
                       uint32_t, rv_bytes *);

#endif
