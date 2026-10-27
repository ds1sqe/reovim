/* Atomic forests over one draft snapshot; unchanged child parses are retained. */
#include <stdlib.h>
#include <stdatomic.h>
#include <string.h>
#include <time.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "grammar.h"
#include "forest.h"
#include "query.h"
#include "perf.h"
#include "work.h"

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

enum { PARSE_BUDGET_NS = 4000000, PARSE_WINDOW_NS = 8000000 };

static uint64_t now(void) {
    struct timespec time;
    if (clock_gettime(CLOCK_MONOTONIC, &time)) return UINT64_MAX;
    return (uint64_t)time.tv_sec * 1000000000 + (uint64_t)time.tv_nsec;
}

static _Thread_local const atomic_int *running_cancel;

int forest_expired(uint64_t deadline) {
    if (running_cancel && atomic_load_explicit(running_cancel,
                                               memory_order_acquire)) return 1;
    return deadline && now() >= deadline;
}

struct forest_work {
    struct forest *next, *previous;
    unsigned char touched[FOREST_TREES + 1], complete[FOREST_TREES + 1];
    unsigned origins[FOREST_TREES + 1];
    unsigned index, budget;
    int stage;
    uint32_t from, to;
    TSParser *parser;
    struct injection_query *query;
    struct injection *groups, *group;
    const struct injection *match;
    uint64_t deadline;
    struct view snapshot;
    atomic_int cancelled;
};

struct forest_job {
    struct forest_work *work;
    uint64_t token;
    TSInputEdit edit;
    int edited;
};

static void work_drop(void *data) {
    struct forest_work *job = data;
    if (!job) return;
    if (job->parser) ts_parser_delete(job->parser);
    query_injections_cancel(job->query);
    query_injections_free(job->groups);
    forest_free(job->previous);
    forest_free(job->next);
    free(job->snapshot.text);
    free(job);
}

void forest_cancel(struct forest_job *job) {
    if (!job) return;
    work_release(job->token);
    work_drop(job->work);
    free(job);
}

static void work_cancel(void *data) {
    struct forest_work *job = data;
    atomic_store_explicit(&job->cancelled, 1, memory_order_release);
}

static const char *input(void *payload, uint32_t at, TSPoint point,
                          uint32_t *count) {
    const struct view *v = payload;
    (void)point;
    *count = at < v->len ? v->len - at : 0;
    return v->text ? (const char *)v->text + (at < v->len ? at : v->len) : "";
}

static bool parse_progress(TSParseState *state) {
    const struct forest_work *job = state->payload;
    return forest_expired(job->deadline);
}

static rv_reply parse(struct view *v, struct forest_work *job) {
    struct parsed *node = &job->next->trees[job->index];
    unsigned origin = job->origins[job->index];
    const TSTree *old = job->previous && origin != UINT32_MAX
        ? job->previous->trees[origin].tree : NULL;
    enum perf_stage stage = old ? PERF_INCREMENTAL : PERF_FRESH;
    uint64_t start;
    if (!job->parser) {
        job->parser = ts_parser_new();
        if (!job->parser ||
            !ts_parser_set_language(job->parser, node->grammar->data) ||
            !ts_parser_set_included_ranges(job->parser, node->ranges, node->count))
            return (rv_reply){RV_NOSPACE, 0};
    }
    start = perf_begin(stage);
    node->tree = ts_parser_parse_with_options(job->parser, old,
        (TSInput){v, input, TSInputEncodingUTF8, NULL},
        (TSParseOptions){job, parse_progress});
    perf_end(stage, start, v, 0);
    if (!node->tree)
        return (rv_reply){forest_expired(job->deadline)
                           ? RV_CANCELLED : RV_NOSPACE, 0};
    ts_parser_delete(job->parser); job->parser = NULL;
    return (rv_reply){RV_OK, 0};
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

uint32_t forest_edited_byte(uint32_t at, const TSInputEdit *edit, int end) {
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

void forest_note_edit(struct forest_job *job, const TSInputEdit *edit) {
    TSInputEdit before, combined, inverse;
    if (!job) return;
    if (!job->edited) {
        job->edit = *edit; job->edited = 1;
        return;
    }
    before = job->edit;
    combined = before;
    inverse = (TSInputEdit){before.start_byte, before.new_end_byte,
        before.old_end_byte, before.start_point, before.new_end_point,
        before.old_end_point};
    if (edit->start_byte < before.start_byte) {
        combined.start_byte = edit->start_byte;
        combined.start_point = edit->start_point;
    }
    if (edit->old_end_byte > before.new_end_byte) {
        combined.old_end_byte += edit->old_end_byte - before.new_end_byte;
        combined.old_end_point = edited_point(edit->old_end_point,
            edit->old_end_byte, &inverse, 1);
    }
    combined.new_end_byte = edit->new_end_byte;
    combined.new_end_point = edit->new_end_point;
    if (before.new_end_byte > edit->old_end_byte) {
        combined.new_end_byte += before.new_end_byte - edit->old_end_byte;
        combined.new_end_point = edited_point(before.new_end_point,
            before.new_end_byte, edit, 1);
    }
    job->edit = combined;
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
        if (!edit) continue;
        copy->dirty = match->dirty ||
            (match->from <= edit->old_end_byte && match->to >= edit->start_byte) ||
            forest_edited_byte(match->from, edit, 0) != match->from ||
            forest_edited_byte(match->to, edit, 1) != match->to;
        if (copy->dirty) *touched |= 2;
        copy->from = forest_edited_byte(match->from, edit, 0);
        copy->to = forest_edited_byte(match->to, edit, 1);
        for (r = 0; r < copy->count; ++r) {
            TSRange *range = &copy->ranges[r];
            range->start_point = edited_point(range->start_point,
                range->start_byte, edit, 0);
            range->end_point = edited_point(range->end_point,
                range->end_byte, edit, 1);
            range->start_byte = forest_edited_byte(range->start_byte, edit, 0);
            range->end_byte = forest_edited_byte(range->end_byte, edit, 1);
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

static rv_reply start_matches(struct view *v, struct forest_work *job) {
    struct parsed *node = &job->next->trees[job->index];
    struct parsed *old = job->previous && job->origins[job->index] != UINT32_MAX
        ? &job->previous->trees[job->origins[job->index]] : NULL;
    uint32_t from = 0, to = v->len;
    if (old) {
        int expanded;
        from = v->changed_from; to = v->changed_to;
        do {
            struct injection *m;
            expanded = 0;
            for (m = old->injections; m; m = m->next) {
                if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
                --job->budget;
                if (!m->dirty && (m->from > to || m->to < from)) continue;
                if (m->from < from) { from = m->from; expanded = 1; }
                if (m->to > to) { to = m->to; expanded = 1; }
            }
        } while (expanded);
    }
    job->from = from; job->to = to;
    return query_injections_start(node->grammar->injections, node, from, to,
                                   &job->budget, &job->query);
}

static rv_reply finish_matches(struct forest_work *job, struct injection *matches) {
    struct parsed *node = &job->next->trees[job->index];
    struct parsed *old = job->previous && job->origins[job->index] != UINT32_MAX
        ? &job->previous->trees[job->origins[job->index]] : NULL;
    for (struct injection *m = matches; m; m = m->next) {
        if (m->from < job->from) job->from = m->from;
        if (m->to > job->to) job->to = m->to;
    }
    if (old) {
        struct injection **tail = &matches, *m = old->injections;
        while (*tail) tail = &(*tail)->next;
        old->injections = NULL;
        while (m) {
            struct injection *next = m->next;
            m->next = NULL;
            if (m->dirty || (m->from <= job->to && m->to >= job->from))
                query_injections_free(m);
            else { *tail = m; tail = &m->next; }
            m = next;
        }
    }
    node->injections = matches;
    return (rv_reply){sort_matches(&node->injections) &&
        cache_bounds(job->next, node->injections) ? RV_OK : RV_NOSPACE, 0};
}

static rv_reply group_match(const rv_calls *k, struct forest_work *job) {
    const struct injection *match = job->match;
    const struct grammar *grammar;
    struct injection *group = NULL, **tail = &job->groups;
    rv_reply result;
    job->match = match->next;
    if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
    --job->budget;
    if (!match->count || !*match->language) return (rv_reply){RV_OK, 0};
    result = grammar_load(k, match->language, 1, &grammar);
    if (result.status == RV_INVALID) return (rv_reply){RV_OK, 0};
    if (result.status != RV_OK) return result;
    for (; *tail; tail = &(*tail)->next) {
        if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
        --job->budget;
        if (match->combined && (*tail)->combined &&
            (*tail)->pattern == match->pattern &&
            !strcmp((*tail)->language, match->language)) {
            group = *tail; break;
        }
    }
    if (group) {
        TSRange *ranges = realloc(group->ranges,
            (group->count + match->count) * sizeof *ranges);
        if (!ranges) return (rv_reply){RV_NOSPACE, 0};
        group->ranges = ranges;
        memcpy(ranges + group->count, match->ranges, match->count * sizeof *ranges);
        group->count += match->count;
    } else {
        group = copy_record(match);
        if (!group) return (rv_reply){RV_NOSPACE, 0};
        *tail = group;
    }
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
        after->depth = before->depth;
        touched[i] = before->touched;
        if (edit && before->count &&
            edit->start_byte <= before->ranges[before->count - 1].end_byte &&
            edit->old_end_byte >= before->ranges[0].start_byte)
            touched[i] |= 2;
        for (r = 0; edit && r < before->count; ++r)
            if (edit->start_byte <= before->ranges[r].end_byte &&
                edit->old_end_byte >= before->ranges[r].start_byte)
                touched[i] |= 1;
        if (!copy_matches(after, before, edit, &touched[i], budget)) {
            forest_free(copy); return NULL;
        }
        after->tree = ts_tree_copy(before->tree);
        if (!after->tree) { forest_free(copy); return NULL; }
        if (edit) ts_tree_edit(after->tree, edit);
        after->touched = touched[i];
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

static TSTree *child_tree(struct parsed *child,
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
            if (touched[i] & 1) return NULL;
            if (!(touched[i] & 2) && descendants_available(old, i, touched, budget))
                *retained = i;
            if (*retained) {
                TSTree *tree = before->tree;
                before->tree = NULL;
                return tree;
            }
            return ts_tree_copy(before->tree);
        }
    return NULL;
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

static rv_reply child(struct view *v, const rv_calls *k, struct forest_work *job) {
    struct forest *forest = job->next;
    struct parsed *node = &forest->trees[job->index], *child;
    struct injection *group = job->group;
    const struct grammar *grammar;
    unsigned retained, index;
    rv_reply result;
    job->group = group->next;
    if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
    --job->budget;
    if (!group->count) return (rv_reply){RV_OK, 0};
    normalize(group);
    result = grammar_load(k, group->language, 1, &grammar);
    if (result.status == RV_INVALID) return (rv_reply){RV_OK, 0};
    if (result.status != RV_OK) return result;
    if (recursive(forest, job->index, grammar, group, v->len))
        return (rv_reply){RV_OK, 0};
    if (node->depth == FOREST_DEPTH || forest->count == FOREST_TREES + 1 ||
        group->count > FOREST_RANGES - forest->ranges)
        return (rv_reply){RV_NOSPACE, 0};
    index = forest->count++;
    child = &forest->trees[index];
    child->grammar = grammar;
    child->depth = node->depth + 1;
    child->parent = job->index;
    child->ranges = group->ranges; group->ranges = NULL;
    child->count = group->count;
    forest->ranges += child->count;
    child->tree = child_tree(child, job->previous, job->touched,
                             &job->budget, &job->origins[index], &retained);
    if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
    if (!retained) return (rv_reply){RV_OK, 0};
    child->injections = job->previous->trees[retained].injections;
    job->previous->trees[retained].injections = NULL;
    if (!cache_bounds(forest, child->injections)) return (rv_reply){RV_NOSPACE, 0};
    result = retain_children(v, forest, index, job->previous, retained,
                              &job->budget, job->complete);
    job->complete[index] = 1;
    return result;
}

static struct forest_work *start(struct view *v, const struct forest *old) {
    struct forest_work *job = calloc(1, sizeof *job);
    if (!job) return NULL;
    job->snapshot = (struct view){.rd = v->rd, .language = v->language,
        .len = v->len, .generation = v->generation,
        .changed_from = v->changed_from, .changed_to = v->changed_to};
    job->snapshot.text = malloc(v->len ? v->len : 1);
    if (!job->snapshot.text) { work_drop(job); return NULL; }
    if (v->len) memcpy(job->snapshot.text, v->text, v->len);
    atomic_init(&job->cancelled, 0);
    job->budget = QUERY_WORK;
    memset(job->origins, 255, sizeof job->origins);
    job->next = calloc(1, sizeof *job->next);
    if (!job->next) { work_drop(job); return NULL; }
    if (old) {
        job->previous = edited(old, NULL, job->touched, &job->budget);
        if (!job->previous) { work_drop(job); return NULL; }
        job->origins[0] = 0;
    }
    job->next->count = 1;
    job->next->trees[0].grammar = v->language;
    return job;
}

static rv_reply advance(struct view *v, const rv_calls *k, struct forest_work *job,
                          uint64_t deadline) {
    rv_reply result = {RV_OK, 0};
    job->deadline = deadline;
    while (job->index < job->next->count) {
        struct parsed *node = &job->next->trees[job->index];
        if (!job->budget) return (rv_reply){RV_NOSPACE, 0};
        if (forest_expired(deadline)) return (rv_reply){RV_PENDING, 0};
        if (job->complete[job->index]) { ++job->index; continue; }
        if (job->stage == 0) {
            if (!node->tree) result = parse(v, job);
            if (result.status != RV_OK) return result;
            result.status = query_status(node->grammar->injections, k);
            if (result.status != RV_OK) return result;
            result = start_matches(v, job);
            if (result.status != RV_OK) return result;
            job->stage = 1;
        } else if (job->stage == 1) {
            struct injection *matches = NULL;
            int done;
            result = query_injections_step(job->query, v, deadline, &matches,
                                             &job->budget, &done);
            if (result.status != RV_OK) return result;
            if (!done) return (rv_reply){RV_PENDING, 0};
            query_injections_cancel(job->query); job->query = NULL;
            result = finish_matches(job, matches);
            job->match = node->injections;
            job->stage = 2;
        } else if (job->stage == 2) {
            if (job->match) result = group_match(k, job);
            else { job->group = job->groups; job->stage = 3; }
        } else if (job->group) result = child(v, k, job);
        else {
            query_injections_free(job->groups); job->groups = NULL;
            ++job->index; job->stage = 0;
        }
        if (result.status != RV_OK) return result;
    }
    return result;
}

static void settled(struct forest *forest) {
    unsigned i;
    for (i = 0; i < forest->count; ++i) {
        struct injection *m;
        forest->trees[i].touched = 0;
        for (m = forest->trees[i].injections; m; m = m->next) m->dirty = 0;
    }
}

rv_reply forest_shift(const struct forest *old, const TSInputEdit *edit,
                        struct forest **out) {
    unsigned char touched[FOREST_TREES + 1] = {0};
    unsigned budget = QUERY_WORK;
    *out = edited(old, edit, touched, &budget);
    return (rv_reply){*out ? RV_OK : RV_NOSPACE, 0};
}

static int same_text(const struct view *v, const struct view *snapshot) {
    return v->len == snapshot->len &&
        (!v->len || !memcmp(v->text, snapshot->text, v->len));
}

static rv_reply finished_snapshot(struct view *v) {
    struct forest_job *pending = v->pending;
    struct forest_work *job = pending->work;
    struct forest *forest = NULL;
    rv_reply result = {RV_OK, 0};
    int same = same_text(v, &job->snapshot);
    int exact = same && !v->fresh;
    settled(job->next);
    if (same) {
        forest = job->next; job->next = NULL;
    } else {
        if (!pending->edited) return (rv_reply){RV_INVALID, 0};
        result = forest_shift(job->next, &pending->edit, &forest);
        if (result.status != RV_OK) return result;
        v->changed_from = pending->edit.start_byte;
        v->changed_to = pending->edit.new_end_byte;
    }
    query_folds_cancel(v);
    query_decorations_invalidate(v);
    forest_free(v->forest);
    v->forest = forest;
    v->unsettled = !exact;
    return result;
}

static rv_reply work_run(void *data) {
    struct forest_work *job = data;
    running_cancel = &job->cancelled;
    uint64_t measured = perf_begin(PERF_FOREST);
    rv_reply result = advance(&job->snapshot, NULL, job, 0);
    if (atomic_load_explicit(&job->cancelled, memory_order_acquire))
        result.status = RV_CANCELLED;
    perf_end(PERF_FOREST, measured, &job->snapshot,
              result.status != RV_OK && result.status != RV_PENDING);
    running_cancel = NULL;
    return result;
}

static int work_ready(struct forest_work *job, const rv_calls *k) {
    if (job->stage != 0 || job->index == job->next->count) return 1;
    struct parsed *node = &job->next->trees[job->index];
    return !node->tree || query_status(node->grammar->injections, k) != RV_PENDING;
}

static rv_reply admitted(struct view *v, const rv_calls *k) {
    struct forest_job *pending = v->pending;
    if (!pending) {
        pending = calloc(1, sizeof *pending);
        if (!pending) return (rv_reply){RV_NOSPACE, 0};
        pending->work = start(v, v->fresh ? NULL : v->forest);
        if (!pending->work) { free(pending); return (rv_reply){RV_NOSPACE, 0}; }
        v->pending = pending; v->fresh = 0;
    }
    if (pending->token || !work_ready(pending->work, k))
        return (rv_reply){RV_OK, 0};
    rv_owned_work work = {pending->work,
        pending->work->snapshot.len + sizeof *pending->work,
        work_run, work_cancel, work_drop};
    rv_reply result = work_start(&work);
    if (result.status == RV_OK) {
        pending->token = result.value;
        pending->work = NULL;
    }
    return result;
}

static rv_reply observed(struct view *v, const rv_calls *k) {
    struct forest_job *pending = v->pending;
    if (!pending || !pending->token) return admitted(v, k);
    rv_owned_work work;
    rv_reply result = work_poll(pending->token, &work);
    if (!work.run && result.status == RV_PENDING) return (rv_reply){RV_OK, 0};
    pending->token = 0;
    pending->work = work.data;
    if (work.run && result.status == RV_PENDING) return admitted(v, k);
    int superseded = pending->edited;
    if (work.run && result.status == RV_OK) {
        result = finished_snapshot(v);
        superseded = 0;
    }
    forest_cancel(pending); v->pending = NULL;
    if (result.status != RV_OK && !superseded) {
        v->parse_error = result.status;
        return result;
    }
    return v->unsettled ? admitted(v, k) : (rv_reply){RV_OK, 0};
}

uint64_t forest_window(struct view *v) {
    uint64_t began = now();
    if (began == UINT64_MAX) return UINT64_MAX;
    return began < v->parse_after ? 0 : began + PARSE_BUDGET_NS;
}

rv_reply forest_pause(struct view *v) {
    uint64_t end = now();
    if (end == UINT64_MAX) return (rv_reply){RV_UNSUPPORTED, 0};
    v->parse_after = end + PARSE_WINDOW_NS;
    return (rv_reply){RV_OK, 0};
}

rv_reply forest_continue(struct view *v, const rv_calls *k) {
    if (v->parse_error) return (rv_reply){v->parse_error, 0};
    if (!v->unsettled) return (rv_reply){RV_OK, 0};
    return observed(v, k);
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
