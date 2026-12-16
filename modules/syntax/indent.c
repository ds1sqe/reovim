/* Pinned nvim-treesitter ancestor indentation over one exact source view. */
#include <limits.h>
#include <stdlib.h>
#include <string.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "forest.h"
#include "grammar.h"
#include "query.h"
#include "perf.h"
#include "indent.h"

struct line { uint32_t row, from, to, white; };
struct indent {
    struct view *view;
    struct indent_node nodes[IND_NODES];
    unsigned count, budget;
    uint32_t rows[IND_DEPTH], processed, width, tabstop;
    struct line line;
    TSNode node;
    int64_t columns;
};

static int charge(struct indent *in, size_t count) {
    if (count >= in->budget) { in->budget = 0; return 0; }
    in->budget -= (unsigned)count;
    return 1;
}

static int white(uint8_t c) {
    return c == ' ' || (c >= 9 && c <= 13);
}

static struct line source_line(struct indent *in, uint32_t from, uint32_t row) {
    struct line line = {row, from, from, 0};
    while (line.to < in->view->len && in->view->text[line.to] != '\n') {
        if (!charge(in, 1)) break;
        ++line.to;
    }
    while (line.white < line.to - from &&
           white(in->view->text[from + line.white])) {
        if (!charge(in, 1)) break;
        ++line.white;
    }
    return line;
}

static int find_line(struct indent *in, uint64_t wanted) {
    uint32_t at = 0;
    uint64_t row = 0;
    if (wanted > in->view->len) return 0;
    while (row < wanted && at < in->view->len) {
        if (!charge(in, 1)) return 0;
        if (in->view->text[at++] == '\n') ++row;
    }
    if (row != wanted || (wanted && at == in->view->len)) return 0;
    in->line = source_line(in, at, (uint32_t)wanted);
    return 1;
}

static uint32_t line_start(struct indent *in, uint32_t at) {
    while (at && in->view->text[at - 1] != '\n') {
        if (!charge(in, 1)) break;
        --at;
    }
    return at;
}

static int64_t source_indent(struct indent *in, uint32_t at) {
    uint64_t columns = 0;
    at = line_start(in, at);
    while (at < in->view->len) {
        uint8_t c = in->view->text[at++];
        if (!charge(in, 1)) break;
        if (c == ' ') ++columns;
        else if (c == '\t') columns += in->tabstop - columns % in->tabstop;
        else break;
        if (columns > INT64_MAX) { in->budget = 0; return 0; }
    }
    return (int64_t)columns;
}

static TSNode at_line(TSNode root, struct line line, uint32_t col) {
    TSPoint from = {line.row, col}, to = {line.row, col + 1};
    return ts_node_descendant_for_point_range(root, from, to);
}

static TSNode previous_node(struct indent *in, TSNode root) {
    struct line line = in->line;
    uint32_t end;
    TSNode node, first;
    for (;;) {
        uint32_t at = line.from;
        while (at < line.to &&
               (in->view->text[at] == ' ' || in->view->text[at] == '\t')) {
            if (!charge(in, 1)) return (TSNode){0};
            ++at;
        }
        if (at < line.to) break;
        if (!line.from) return (TSNode){0};
        at = line_start(in, line.from - 1);
        line = source_line(in, at, line.row - 1);
    }
    end = line.to;
    while (end > line.from && white(in->view->text[end - 1])) {
        if (!charge(in, 1)) return (TSNode){0};
        --end;
    }
    if (end < line.from + line.white) end = line.from + line.white;
    node = at_line(root, line, end - line.from - 1);
    if (ts_node_is_null(node) || !strstr(ts_node_type(node), "comment"))
        return node;
    first = at_line(root, line, line.white);
    if (ts_node_is_null(first) || ts_node_eq(first, node)) return node;
    end = line.from + ts_node_start_point(node).column;
    while (end > line.from && white(in->view->text[end - 1])) {
        if (!charge(in, 1)) return (TSNode){0};
        --end;
    }
    return at_line(root, line, end - line.from - 1);
}

static struct indent_node *fact(struct indent *in, TSNode node) {
    unsigned i;
    for (i = 0; i < in->count; ++i) {
        if (!charge(in, 1)) return NULL;
        if (ts_node_eq(in->nodes[i].node, node)) return &in->nodes[i];
    }
    return NULL;
}

static int ancestors(struct indent *in, TSNode node) {
    unsigned depth = 0;
    for (; !ts_node_is_null(node); node = ts_node_parent(node)) {
        if (++depth > IND_DEPTH || !charge(in, 1)) return 0;
        if (fact(in, node)) continue;
        if (in->count == IND_NODES) return 0;
        in->nodes[in->count++].node = node;
    }
    return in->budget != 0;
}

static int comment_language(const char *name) {
    return !strcmp(name, "comment") || !strcmp(name, "luadoc") ||
        !strcmp(name, "javadoc") || !strcmp(name, "jsdoc") ||
        !strcmp(name, "phpdoc");
}

static const struct parsed *selected(struct indent *in) {
    const struct parsed *best = NULL;
    unsigned i;
    for (i = 0; i < in->view->forest->count; ++i) {
        const struct parsed *tree = &in->view->forest->trees[i];
        uint32_t r;
        if (comment_language(tree->grammar->name)) continue;
        if (best && tree->depth <= best->depth) continue;
        if (!i) { best = tree; continue; }
        for (r = 0; r < tree->count; ++r) {
            uint32_t at = in->line.from;
            TSRange range = tree->ranges[r];
            if (!charge(in, 1)) return NULL;
            if (range.start_byte <= at && (at < range.end_byte ||
                (at == in->view->len && at == range.end_byte))) {
                best = tree; break;
            }
        }
    }
    return best;
}

static int add(struct indent *in, int64_t amount) {
    if ((amount > 0 && in->columns > INT64_MAX - amount) ||
        (amount < 0 && in->columns < INT64_MIN - amount)) return 0;
    in->columns += amount;
    return 1;
}

static int processed(struct indent *in, uint32_t row) {
    unsigned i;
    for (i = 0; i < in->processed; ++i) {
        if (!charge(in, 1)) return 1;
        if (in->rows[i] == row) return 1;
    }
    return 0;
}

struct delimiter { TSNode node; int last; };
static struct delimiter delimiter(struct indent *in, TSNode node,
                                    const char *type) {
    uint32_t i;
    if (!type) return (struct delimiter){node, 0};
    for (i = 0; i < ts_node_child_count(node); ++i) {
        TSNode child = ts_node_child(node, i);
        uint32_t at, end;
        if (!charge(in, strlen(type) + 1)) break;
        if (strcmp(ts_node_type(child), type)) continue;
        at = line_start(in, ts_node_start_byte(child));
        end = at;
        while (end < in->view->len && in->view->text[end] != '\n') {
            if (!charge(in, 1)) return (struct delimiter){0};
            ++end;
        }
        at += ts_node_end_point(child).column;
        while (at < end) {
            uint8_t c = in->view->text[at++];
            if (!charge(in, strlen(type) + 1))
                return (struct delimiter){0};
            if (!white(c) && (!c || !strchr(type, c)))
                return (struct delimiter){child, 0};
        }
        return (struct delimiter){child, 1};
    }
    return (struct delimiter){0};
}

static int align(struct indent *in, TSNode node,
                    struct indent_metadata metadata, int *absolute, int *did) {
    struct delimiter open = delimiter(in, node, metadata.open);
    struct delimiter close = delimiter(in, node, metadata.close);
    uint32_t orow, crow = UINT32_MAX;
    if (ts_node_is_null(open.node)) return 1;
    *did = 1;
    orow = ts_node_start_point(open.node).row;
    if (!ts_node_is_null(close.node))
        crow = ts_node_start_point(close.node).row;
    if (open.last) {
        if (!add(in, in->width)) return 0;
        if (close.last && crow < in->line.row) {
            if (!add(in, -(int64_t)in->width)) return 0;
            if (in->columns < 0) in->columns = 0;
        }
    } else if (close.last && crow != orow && crow < in->line.row) {
        if (!add(in, -(int64_t)in->width)) return 0;
        if (in->columns < 0) in->columns = 0;
    } else {
        in->columns = (int64_t)ts_node_start_point(open.node).column +
            metadata.increment;
        *absolute = 1;
    }
    if (crow != UINT32_MAX && crow != orow && crow == in->line.row &&
        (metadata.flags & IND_AVOID_LAST)) {
        int64_t base = source_indent(in, ts_node_start_byte(open.node));
        if (base > INT64_MAX - in->width) return 0;
        if (in->columns <= base + in->width && !add(in, in->width)) return 0;
    }
    return in->budget != 0;
}

static int calculate(struct indent *in) {
    TSNode node = in->node;
    unsigned depth = 0;
    struct indent_node *initial = fact(in, node);
    if (initial && (initial->kinds & (1u << IND_ZERO))) {
        in->columns = 0; return 1;
    }
    for (; !ts_node_is_null(node); node = ts_node_parent(node)) {
        struct indent_node *info = fact(in, node);
        TSPoint start = ts_node_start_point(node);
        TSPoint end = ts_node_end_point(node);
        TSNode parent = ts_node_parent(node);
        unsigned kinds;
        int did = 0, should, error, absolute = 0;
        if (++depth > IND_DEPTH || !info) return 0;
        kinds = info->kinds;
        if (start.row < in->line.row && in->line.row <= end.row) {
            if (!(kinds & ((1u << IND_BEGIN) | (1u << IND_ALIGN))) &&
                (kinds & (1u << IND_AUTO))) { in->columns = -1; return 1; }
            if (!(kinds & (1u << IND_BEGIN)) &&
                (kinds & (1u << IND_IGNORE))) { in->columns = 0; return 1; }
        }
        should = !processed(in, start.row);
        if (should && (((kinds & (1u << IND_BRANCH)) &&
            start.row == in->line.row) || ((kinds & (1u << IND_DEDENT)) &&
            start.row != in->line.row))) {
            if (!add(in, -(int64_t)in->width)) return 0;
            did = 1;
        }
        error = should && !ts_node_is_null(parent) && ts_node_has_error(parent);
        if (should && (kinds & (1u << IND_BEGIN)) &&
            (start.row != end.row || error || (info->begin & IND_IMMEDIATE)) &&
            (start.row != in->line.row || (info->begin & IND_SAME_LINE))) {
            if (!add(in, in->width)) return 0;
            did = 1;
        }
        if (error && !(kinds & (1u << IND_ALIGN)) &&
            !ts_node_is_null(info->child)) {
            info->align = info->child_align; kinds |= 1u << IND_ALIGN;
        }
        if (should && (kinds & (1u << IND_ALIGN)) &&
            (start.row != end.row || error) && start.row != in->line.row) {
            if (!align(in, node, info->align, &absolute, &did)) return 0;
            if (absolute) return 1;
        }
        if (did) in->rows[in->processed++] = start.row;
    }
    return in->budget != 0;
}

static rv_reply indentation(struct indent *in, const rv_calls *k,
                               uint64_t line) {
    const struct parsed *tree;
    TSNode root, current, previous = {0};
    rv_reply result;
    if (!find_line(in, line))
        return (rv_reply){in->budget ? RV_INVALID : RV_NOSPACE, 0};
    tree = selected(in);
    if (!in->budget) return (rv_reply){RV_NOSPACE, 0};
    if (!tree) return (rv_reply){RV_OK, 0};
    root = ts_tree_root_node(tree->tree);
    current = at_line(root, in->line, in->line.white);
    if (in->line.white == in->line.to - in->line.from)
        previous = previous_node(in, root);
    if (!ancestors(in, current) || !ancestors(in, previous))
        return (rv_reply){RV_NOSPACE, 0};
    result = query_indent_nodes(in->view, k, tree, in->nodes,
                                in->count, &in->budget);
    if (result.status != RV_OK) return result;
    in->node = current;
    if (in->line.white == in->line.to - in->line.from) {
        struct indent_node *last = fact(in, previous);
        if (!last || !(last->kinds & (1u << IND_END))) in->node = previous;
    }
    if (ts_node_start_byte(root))
        in->columns = source_indent(in, ts_node_start_byte(root));
    return (rv_reply){calculate(in) ? RV_OK : RV_NOSPACE, 0};
}

rv_reply indent_read(struct view *v, const rv_calls *k, uint64_t line,
                       uint32_t width, uint32_t tabstop, rv_bytes *out) {
    struct indent *in = NULL;
    rv_reply result = {RV_INVALID, 0};
    uint64_t start = perf_begin(PERF_QUERY), value;
    unsigned i;
    if (!width || !tabstop) goto done;
    in = calloc(1, sizeof *in);
    if (!in) { result.status = RV_NOSPACE; goto done; }
    in->view = v; in->budget = QUERY_WORK;
    in->width = width; in->tabstop = tabstop;
    result = indentation(in, k, line);
    if (!in->budget) result.status = RV_NOSPACE;
    if (result.status == RV_OK && !view_answer(v, 16))
        result.status = RV_NOSPACE;
    if (result.status == RV_OK) {
        value = (uint64_t)in->columns;
        for (i = 0; i < 8; ++i) {
            v->answer[i] = (uint8_t)(v->generation >> (8 * i));
            v->answer[8 + i] = (uint8_t)(value >> (8 * i));
        }
        *out = (rv_bytes){v->answer, 16};
    }
done:
    free(in);
    perf_end(PERF_QUERY, start, v,
             result.status != RV_OK && result.status != RV_BUSY);
    return result;
}
