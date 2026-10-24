/* Atomic forests over one draft snapshot; unchanged child parses are retained. */
#include <stdlib.h>
#include <string.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "grammar.h"
#include "forest.h"
#include "query.h"
#include "perf.h"

void forest_free(struct forest *forest) {
    unsigned i;
    if (!forest) return;
    for (i = 0; i < forest->count; ++i) {
        ts_tree_delete(forest->trees[i].tree);
        free(forest->trees[i].ranges);
        query_injections_free(forest->trees[i].injections);
    }
    free(forest);
}

static TSTree *parse(struct view *v, const struct parsed *parsed,
                     const TSTree *old) {
    enum perf_stage stage = old ? PERF_INCREMENTAL : PERF_FRESH;
    uint64_t start = perf_begin(stage);
    TSParser *parser = ts_parser_new();
    TSTree *tree = NULL;
    if (parser && ts_parser_set_language(parser, parsed->grammar->data) &&
        ts_parser_set_included_ranges(parser, parsed->ranges, parsed->count))
        tree = ts_parser_parse_string(parser, old,
            v->text ? (const char *)v->text : "", v->len);
    if (parser) ts_parser_delete(parser);
    perf_end(stage, start, v, tree == NULL);
    return tree;
}

static int range_order(const void *a, const void *b) {
    const TSRange *x = a, *y = b;
    if (x->start_byte != y->start_byte)
        return x->start_byte < y->start_byte ? -1 : 1;
    return x->end_byte < y->end_byte ? -1 : x->end_byte != y->end_byte;
}

static void normalize(struct injection *group) {
    uint32_t i, used = 0;
    qsort(group->ranges, group->count, sizeof *group->ranges, range_order);
    for (i = 0; i < group->count; ++i) {
        TSRange range = group->ranges[i];
        if (used && range.start_byte <= group->ranges[used - 1].end_byte) {
            if (range.end_byte > group->ranges[used - 1].end_byte) {
                group->ranges[used - 1].end_byte = range.end_byte;
                group->ranges[used - 1].end_point = range.end_point;
            }
        } else group->ranges[used++] = range;
    }
    group->count = used;
}

static int same_ranges(const TSRange *a, uint32_t na,
                        const TSRange *b, uint32_t nb) {
    uint32_t i;
    if (na != nb) return 0;
    for (i = 0; i < na; ++i)
        if (a[i].start_byte != b[i].start_byte ||
            a[i].end_byte != b[i].end_byte ||
            a[i].start_point.row != b[i].start_point.row ||
            a[i].start_point.column != b[i].start_point.column ||
            a[i].end_point.row != b[i].end_point.row ||
            a[i].end_point.column != b[i].end_point.column) return 0;
    return 1;
}

static int recursive(const struct forest *forest, unsigned parent,
                       const struct grammar *grammar,
                       const struct injection *group, uint32_t len) {
    for (;;) {
        const struct parsed *node = &forest->trees[parent];
        if (node->grammar == grammar) {
            if (node->count && same_ranges(node->ranges, node->count,
                                           group->ranges, group->count))
                return 1;
            if (!node->count && group->count == 1 &&
                group->ranges[0].start_byte == 0 &&
                group->ranges[0].end_byte == len) return 1;
        }
        if (!parent) return 0;
        parent = node->parent;
    }
}

static struct injection *copy_record(const struct injection *before) {
    struct injection *copy = malloc(sizeof *copy);
    if (!copy) return NULL;
    *copy = *before;
    copy->next = NULL;
    copy->ranges = NULL;
    if (before->count) {
        copy->ranges = malloc(before->count * sizeof *copy->ranges);
        if (!copy->ranges) { free(copy); return NULL; }
        memcpy(copy->ranges, before->ranges,
               before->count * sizeof *copy->ranges);
    }
    return copy;
}

static uint32_t edited_byte(uint32_t at, const TSInputEdit *edit, int end) {
    if (at < edit->start_byte || (!end && at == edit->start_byte)) return at;
    if (at >= edit->old_end_byte)
        return at - edit->old_end_byte + edit->new_end_byte;
    return end ? edit->new_end_byte : edit->start_byte;
}

static TSPoint edited_point(TSPoint point, uint32_t at,
                             const TSInputEdit *edit, int end) {
    if (at < edit->start_byte || (!end && at == edit->start_byte)) return point;
    if (at < edit->old_end_byte)
        return end ? edit->new_end_point : edit->start_point;
    if (point.row == edit->old_end_point.row) {
        point.column = point.column - edit->old_end_point.column +
                       edit->new_end_point.column;
        point.row = edit->new_end_point.row;
    } else point.row = point.row - edit->old_end_point.row + edit->new_end_point.row;
    return point;
}

static int copy_matches(struct parsed *after, const struct parsed *before,
                         const TSInputEdit *edit, unsigned char *touched,
                         unsigned *budget) {
    struct injection **tail = &after->injections;
    const struct injection *match;
    for (match = before->injections; match; match = match->next) {
        struct injection *copy;
        uint32_t r;
        if (match->count + 1 >= *budget) { *budget = 0; return 0; }
        *budget -= match->count + 1;
        copy = copy_record(match);
        if (!copy) return 0;
        *tail = copy; tail = &copy->next;
        copy->dirty = match->dirty ||
            (match->from <= edit->old_end_byte && match->to >= edit->start_byte) ||
            edited_byte(match->from, edit, 0) != match->from ||
            edited_byte(match->to, edit, 1) != match->to;
        if (copy->dirty) *touched |= 2;
        copy->from = edited_byte(match->from, edit, 0);
        copy->to = edited_byte(match->to, edit, 1);
        for (r = 0; r < copy->count; ++r) {
            TSRange *range = &copy->ranges[r];
            range->start_point = edited_point(range->start_point,
                range->start_byte, edit, 0);
            range->end_point = edited_point(range->end_point,
                range->end_byte, edit, 1);
            range->start_byte = edited_byte(range->start_byte, edit, 0);
            range->end_byte = edited_byte(range->end_byte, edit, 1);
        }
    }
    return 1;
}

static int cache_bounds(struct forest *forest, const struct injection *matches) {
    for (; matches; matches = matches->next) {
        if (forest->records == FOREST_RANGES ||
            matches->count > FOREST_RANGES - forest->cached_ranges) return 0;
        ++forest->records;
        forest->cached_ranges += matches->count;
    }
    return 1;
}

static int match_order(const void *a, const void *b) {
    const struct injection *x = *(const struct injection *const *)a;
    const struct injection *y = *(const struct injection *const *)b;
    uint32_t r;
    int name;
    if (x->from != y->from) return x->from < y->from ? -1 : 1;
    if (x->to != y->to) return x->to > y->to ? -1 : 1;
    if (x->pattern != y->pattern) return x->pattern < y->pattern ? -1 : 1;
    name = strcmp(x->language, y->language);
    if (name) return name;
    if (x->count != y->count) return x->count < y->count ? -1 : 1;
    for (r = 0; r < x->count; ++r) {
        if (x->ranges[r].start_byte != y->ranges[r].start_byte)
            return x->ranges[r].start_byte < y->ranges[r].start_byte ? -1 : 1;
        if (x->ranges[r].end_byte != y->ranges[r].end_byte)
            return x->ranges[r].end_byte < y->ranges[r].end_byte ? -1 : 1;
    }
    return 0;
}

static int sort_matches(struct injection **head) {
    struct injection *m, **items;
    unsigned count = 0, i;
    for (m = *head; m; m = m->next)
        if (++count > FOREST_RANGES) return 0;
    if (!count) return 1;
    items = malloc(count * sizeof *items);
    if (!items) return 0;
    for (m = *head, i = 0; m; m = m->next) items[i++] = m;
    qsort(items, count, sizeof *items, match_order);
    *head = items[0];
    for (i = 1; i < count; ++i) items[i - 1]->next = items[i];
    items[count - 1]->next = NULL;
    free(items);
    return 1;
}

static rv_reply refresh_matches(struct view *v,
                                 struct parsed *node, struct parsed *old,
                                 const TSInputEdit *edit, unsigned *budget) {
    uint32_t from = 0, to = v->len;
    struct injection *matches = NULL;
    rv_reply result;
    if (old) {
        int expanded;
        from = edit->start_byte; to = edit->new_end_byte;
        do {
            struct injection *m;
            expanded = 0;
            for (m = old->injections; m; m = m->next) {
                if (!*budget) return (rv_reply){RV_NOSPACE, 0};
                --*budget;
                if (!m->dirty && (m->from > to || m->to < from)) continue;
                if (m->from < from) { from = m->from; expanded = 1; }
                if (m->to > to) { to = m->to; expanded = 1; }
            }
        } while (expanded);
    }
    TSNode root = ts_tree_root_node(node->tree);
    if (!old || (ts_node_start_byte(root) <= to && ts_node_end_byte(root) >= from)) {
        result = query_injections(node->grammar->injections, v, node,
                                   from, to, &matches, budget);
        if (result.status != RV_OK) return result;
    }
    if (old) {
        struct injection **tail = &matches, *m = old->injections;
        while (*tail) tail = &(*tail)->next;
        old->injections = NULL;
        while (m) {
            struct injection *next = m->next;
            m->next = NULL;
            if (m->dirty || (m->from <= to && m->to >= from))
                query_injections_free(m);
            else { *tail = m; tail = &m->next; }
            m = next;
        }
    }
    node->injections = matches;
    return (rv_reply){sort_matches(&node->injections) ? RV_OK : RV_NOSPACE, 0};
}

static rv_reply grouped_matches(const rv_calls *k, const struct injection *matches,
                        struct injection **out, unsigned *budget) {
    struct injection *head = NULL, **tail = &head;
    for (; matches; matches = matches->next) {
        const struct grammar *grammar;
        struct injection *group = NULL;
        rv_reply result;
        if (!*budget) { query_injections_free(head); return (rv_reply){RV_NOSPACE, 0}; }
        --*budget;
        if (!matches->count || !*matches->language) continue;
        result = grammar_load(k, matches->language, 1, &grammar);
        if (result.status == RV_INVALID) continue;
        if (result.status != RV_OK) { query_injections_free(head); return result; }
        if (matches->combined)
            for (group = head; group; group = group->next) {
                if (!*budget) { query_injections_free(head); return (rv_reply){RV_NOSPACE, 0}; }
                --*budget;
                if (group->combined && group->pattern == matches->pattern &&
                    !strcmp(group->language, matches->language)) break;
            }
        if (group) {
            TSRange *ranges = realloc(group->ranges,
                (group->count + matches->count) * sizeof *ranges);
            if (!ranges) { query_injections_free(head); return (rv_reply){RV_NOSPACE, 0}; }
            group->ranges = ranges;
            memcpy(ranges + group->count, matches->ranges,
                   matches->count * sizeof *ranges);
            group->count += matches->count;
        } else {
            group = copy_record(matches);
            if (!group) { query_injections_free(head); return (rv_reply){RV_NOSPACE, 0}; }
            *tail = group; tail = &group->next;
        }
    }
    *out = head;
    return (rv_reply){RV_OK, 0};
}

static struct forest *edited(const struct forest *old, const TSInputEdit *edit,
                              unsigned char touched[FOREST_TREES + 1],
                              unsigned *budget) {
    struct forest *copy = calloc(1, sizeof *copy);
    unsigned i;
    if (!copy) return NULL;
    copy->count = old->count;
    for (i = 0; i < old->count; ++i) {
        const struct parsed *before = &old->trees[i];
        struct parsed *after = &copy->trees[i];
        uint32_t r;
        after->grammar = before->grammar;
        after->parent = before->parent;
        if (before->count &&
            edit->start_byte <= before->ranges[before->count - 1].end_byte &&
            edit->old_end_byte >= before->ranges[0].start_byte)
            touched[i] |= 2;
        for (r = 0; r < before->count; ++r)
            if (edit->start_byte <= before->ranges[r].end_byte &&
                edit->old_end_byte >= before->ranges[r].start_byte)
                touched[i] |= 1;
        if (!copy_matches(after, before, edit, &touched[i], budget)) {
            forest_free(copy); return NULL;
        }
        after->tree = ts_tree_copy(before->tree);
        if (!after->tree) { forest_free(copy); return NULL; }
        ts_tree_edit(after->tree, edit);
        if (i) {
            after->ranges = ts_tree_included_ranges(after->tree, &after->count);
            if (!after->ranges) { forest_free(copy); return NULL; }
        }
    }
    return copy;
}

static int descendants_available(const struct forest *old, unsigned parent,
                                  const unsigned char *touched,
                                  unsigned *budget) {
    unsigned i;
    for (i = 1; i < old->count; ++i) {
        unsigned ancestor = old->trees[i].parent;
        while (ancestor && ancestor != parent) {
            if (!*budget) return 0;
            --*budget;
            ancestor = old->trees[ancestor].parent;
        }
        if (ancestor == parent &&
            (!old->trees[i].tree || (touched[i] & 2))) return 0;
    }
    return 1;
}

static TSTree *child_tree(struct view *v, struct parsed *child,
                           struct forest *old, const unsigned char *touched,
                           unsigned *budget, unsigned *matched,
                           unsigned *retained) {
    unsigned i;
    *retained = 0; *matched = UINT32_MAX;
    if (old)
        for (i = 1; i < old->count; ++i) {
            struct parsed *before = &old->trees[i];
            if (!*budget) return NULL;
            --*budget;
            if (!before->tree || before->grammar != child->grammar ||
                !same_ranges(before->ranges, before->count,
                             child->ranges, child->count)) continue;
            *matched = i;
            if (touched[i] & 1) return parse(v, child, before->tree);
            if (!(touched[i] & 2) && descendants_available(old, i, touched, budget))
                *retained = i;
            if (*retained) {
                TSTree *tree = before->tree;
                before->tree = NULL;
                return tree;
            }
            return ts_tree_copy(before->tree);
        }
    return parse(v, child, NULL);
}

static rv_reply retain_children(struct view *v, struct forest *next,
                                 unsigned parent, struct forest *old,
                                 unsigned origin, unsigned *budget,
                                 unsigned char *complete) {
    unsigned i;
    for (i = 1; i < old->count; ++i) {
        struct parsed *before = &old->trees[i], *after;
        struct injection group = {.ranges = before->ranges,
                                   .count = before->count};
        unsigned index;
        if (!*budget) return (rv_reply){RV_NOSPACE, 0};
        --*budget;
        if (before->parent != origin) continue;
        if (recursive(next, parent, before->grammar, &group, v->len)) continue;
        if (next->trees[parent].depth == FOREST_DEPTH ||
            next->count == FOREST_TREES + 1 ||
            before->count > FOREST_RANGES - next->ranges)
            return (rv_reply){RV_NOSPACE, 0};
        index = next->count++;
        after = &next->trees[index];
        *after = *before;
        before->tree = NULL; before->ranges = NULL; before->injections = NULL;
        if (!cache_bounds(next, after->injections)) return (rv_reply){RV_NOSPACE, 0};
        after->parent = parent;
        after->depth = next->trees[parent].depth + 1;
        next->ranges += after->count;
        complete[index] = 1;
        rv_reply result = retain_children(v, next, index, old, i, budget,
                                          complete);
        if (result.status != RV_OK) return result;
    }
    return (rv_reply){RV_OK, 0};
}

static rv_reply children(struct view *v, const rv_calls *k,
                          struct forest *forest, unsigned parent,
                          struct forest *old, const unsigned char *touched,
                          unsigned *budget, unsigned char *complete,
                          unsigned *origins, const TSInputEdit *edit) {
    struct injection *groups = NULL, *group;
    struct parsed *node = &forest->trees[parent];
    struct parsed *before = old && origins[parent] != UINT32_MAX
        ? &old->trees[origins[parent]] : NULL;
    rv_reply result = refresh_matches(v, node, before, edit, budget);
    if (result.status != RV_OK) return result;
    if (!cache_bounds(forest, node->injections)) return (rv_reply){RV_NOSPACE, 0};
    result = grouped_matches(k, node->injections, &groups, budget);
    if (result.status != RV_OK) return result;
    for (group = groups; group; group = group->next) {
        const struct grammar *grammar;
        struct parsed *child;
        unsigned retained = 0, index;
        if (!*budget) { result.status = RV_NOSPACE; break; }
        --*budget;
        if (!group->count) continue;
        normalize(group);
        result = grammar_load(k, group->language, 1, &grammar);
        if (result.status == RV_INVALID) { result.status = RV_OK; continue; }
        if (result.status != RV_OK) break;
        if (recursive(forest, parent, grammar, group, v->len)) continue;
        if (node->depth == FOREST_DEPTH || forest->count == FOREST_TREES + 1 ||
            group->count > FOREST_RANGES - forest->ranges) {
            result.status = RV_NOSPACE; break;
        }
        index = forest->count++;
        child = &forest->trees[index];
        child->grammar = grammar;
        child->depth = node->depth + 1;
        child->parent = parent;
        child->ranges = group->ranges; group->ranges = NULL;
        child->count = group->count;
        forest->ranges += child->count;
        child->tree = child_tree(v, child, old, touched, budget,
                                  &origins[index], &retained);
        if (!child->tree) { result.status = RV_NOSPACE; break; }
        if (retained) {
            child->injections = old->trees[retained].injections;
            old->trees[retained].injections = NULL;
            if (!cache_bounds(forest, child->injections)) { result.status = RV_NOSPACE; break; }
            /* No changed byte lies in this subtree's bounding span. */
            result = retain_children(v, forest, index, old, retained,
                                      budget, complete);
            if (result.status != RV_OK) break;
            complete[index] = 1;
        }
    }
    query_injections_free(groups);
    return result;
}

rv_reply forest_build(struct view *v, const rv_calls *k,
                      const struct forest *old, const TSInputEdit *edit,
                      struct forest **out) {
    struct forest *next = calloc(1, sizeof *next), *previous = NULL;
    unsigned char touched[FOREST_TREES + 1] = {0};
    unsigned char complete[FOREST_TREES + 1] = {0};
    unsigned i, budget = QUERY_WORK;
    unsigned origins[FOREST_TREES + 1];
    memset(origins, 255, sizeof origins);
    rv_reply result = {RV_NOSPACE, 0};
    if (!next) return result;
    if (old) {
        previous = edited(old, edit, touched, &budget);
        origins[0] = 0;
        if (!previous) goto done;
    }
    next->count = 1;
    next->trees[0].grammar = v->language;
    next->trees[0].tree = parse(v, &next->trees[0],
                               previous ? previous->trees[0].tree : NULL);
    if (!next->trees[0].tree) goto done;
    for (i = 0; i < next->count; ++i) {
        if (complete[i]) continue;
        result = children(v, k, next, i, previous, touched, &budget, complete,
                           origins, edit);
        if (result.status != RV_OK) goto done;
    }
    if (!budget) { result.status = RV_NOSPACE; goto done; }
    *out = next; next = NULL;
done:
    forest_free(previous);
    forest_free(next);
    return result;
}

const struct parsed *forest_at(const struct view *v, uint32_t at) {
    const struct parsed *selected = &v->forest->trees[0];
    unsigned i;
    for (i = 1; i < v->forest->count; ++i) {
        const struct parsed *tree = &v->forest->trees[i];
        uint32_t r;
        if (tree->depth <= selected->depth) continue;
        for (r = 0; r < tree->count; ++r)
            if (tree->ranges[r].start_byte <= at &&
                (at < tree->ranges[r].end_byte ||
                 (at == v->len && at == tree->ranges[r].end_byte))) {
                selected = tree; break;
            }
    }
    return selected;
}
