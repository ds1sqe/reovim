/* Private view state, watched snapshots and incremental trees. */
#include <stdlib.h>
#include <string.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "query.h"
#include "perf.h"

enum { EDIT_BYTES = 65536, NODE_DEPTH = 256, KIND_BYTES = 128 };

static uint64_t get64(const uint8_t *p) {
    uint64_t value = 0;
    size_t i;
    for (i = 0; i < 8; ++i)
        value |= (uint64_t)p[i] << (8 * i);
    return value;
}

static uint32_t get32(const uint8_t *p) {
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 |
           (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static void put64(uint8_t *p, uint64_t value) {
    size_t i;
    for (i = 0; i < 8; ++i)
        p[i] = (uint8_t)(value >> (8 * i));
}

static void put32(uint8_t *p, uint32_t value) {
    size_t i;
    for (i = 0; i < 4; ++i)
        p[i] = (uint8_t)(value >> (8 * i));
}

static rv_reply submit(const rv_calls *k, uint8_t *request, size_t len,
                       uint8_t tag, rv_bytes *out) {
    rv_bytes reply;
    rv_reply result = k->submit(k->ctx, (rv_bytes){request, len}, &reply);
    if (result.status != RV_OK)
        return result;
    if (reply.len == 11 && reply.ptr[8] == 2 && reply.ptr[9] == 1 &&
        reply.ptr[10] < 9)
        return (rv_reply){reply.ptr[10] + 1, 0};
    if (reply.len < 11 || reply.ptr[8] != 2 || reply.ptr[9] != 0 ||
        reply.ptr[10] != tag)
        return (rv_reply){RV_INVALID, 0};
    *out = (rv_bytes){reply.ptr + 11, reply.len - 11};
    return (rv_reply){RV_OK, 0};
}

rv_reply source_close(const rv_calls *k, rv_handle h) {
    uint8_t request[18] = {0};
    rv_bytes out;
    request[8] = 1;
    request[9] = 6;
    put64(request + 10, h);
    return submit(k, request, sizeof request, 0, &out);
}

static uint64_t cursor;

void view_reset_cursor(void) { cursor = 0; }

rv_reply view_watch(struct view *v, const rv_calls *k) {
    uint8_t request[19] = {0};
    rv_bytes out;
    request[8] = 1;
    request[9] = 5;
    put64(request + 10, v->source);
    request[18] = 1;
    v->dirty = 1;
    return submit(k, request, sizeof request, 0, &out);
}

static rv_reply poll(const rv_calls *k, struct view *views) {
    uint8_t request[18] = {0};
    rv_bytes out;
    uint32_t count, i;
    size_t at = 4;
    rv_reply result;
    request[8] = 1;
    request[9] = 9;
    put64(request + 10, cursor);
    result = submit(k, request, sizeof request, 7, &out);
    if (result.status != RV_OK)
        return result;
    if (out.len < 16)
        return (rv_reply){RV_INVALID, 0};
    count = get32(out.ptr);
    for (i = 0; i < count; ++i) {
        uint64_t rd;
        uint8_t kind, child;
        struct view *v;
        if (out.len - at < 18)
            return (rv_reply){RV_INVALID, 0};
        rd = get64(out.ptr + at + 8);
        kind = out.ptr[at + 16];
        child = out.ptr[at + 17];
        if (kind > 6 || child > 1 || out.len - at < 18 + 8u * child)
            return (rv_reply){RV_INVALID, 0};
        at += 18 + 8u * child;
        for (v = views; v; v = v->next) {
            if (!v->source || (kind != 6 && v->source_rd != rd))
                continue;
            v->dirty = 1;
            if (kind == 6)
                v->fresh = 1;
            if (kind == 5)
                v->gone = 1;
        }
    }
    if (out.len - at != 12 || get32(out.ptr + at + 8) != 0)
        return (rv_reply){RV_INVALID, 0};
    /* Since reports ring gaps as Overflow; filtered gaps are normal. */
    cursor = get64(out.ptr + at);
    return (rv_reply){RV_OK, 0};
}

static int utf8(const uint8_t *s, size_t len) {
    size_t i = 0;
    while (i < len) {
        uint32_t cp, min;
        unsigned count;
        uint8_t c = s[i++];
        if (c < 0x80)
            continue;
        if (c >= 0xc2 && c <= 0xdf) {
            cp = c & 0x1f; count = 1; min = 0x80;
        } else if (c >= 0xe0 && c <= 0xef) {
            cp = c & 0x0f; count = 2; min = 0x800;
        } else if (c >= 0xf0 && c <= 0xf4) {
            cp = c & 7; count = 3; min = 0x10000;
        } else {
            return 0;
        }
        if (len - i < count)
            return 0;
        while (count--) {
            c = s[i++];
            if ((c & 0xc0) != 0x80)
                return 0;
            cp = (cp << 6) | (c & 0x3f);
        }
        if (cp < min || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff))
            return 0;
    }
    return 1;
}

static rv_reply snapshot(const rv_calls *k, rv_handle h, uint8_t **text,
                         uint32_t *len) {
    uint8_t request[30] = {0}, *bytes = NULL;
    size_t used = 0, capacity = 0;
    request[8] = 1;
    request[9] = 2;
    put64(request + 10, h);
    put32(request + 26, EDIT_BYTES);
    for (;;) {
        rv_bytes out;
        uint32_t count;
        rv_reply result;
        put64(request + 18, used);
        result = submit(k, request, sizeof request, 4, &out);
        if (result.status != RV_OK) {
            free(bytes);
            return result;
        }
        if (out.len < 4 || (count = get32(out.ptr)) > EDIT_BYTES ||
            out.len - 4 != count) {
            free(bytes);
            return (rv_reply){RV_INVALID, 0};
        }
        if (count == 0)
            break;
        if (count > UINT32_MAX - used) {
            free(bytes);
            return (rv_reply){RV_NOSPACE, 0};
        }
        if (used + count > capacity) {
            size_t next = capacity ? capacity * 2 : EDIT_BYTES;
            uint8_t *grown;
            if (next > UINT32_MAX)
                next = UINT32_MAX;
            grown = realloc(bytes, next);
            if (!grown) {
                free(bytes);
                return (rv_reply){RV_NOSPACE, 0};
            }
            bytes = grown;
            capacity = next;
        }
        memcpy(bytes + used, out.ptr + 4, count);
        used += count;
    }
    if (!utf8(bytes, used)) {
        free(bytes);
        return (rv_reply){RV_INVALID, 0};
    }
    *text = bytes;
    *len = (uint32_t)used;
    return (rv_reply){RV_OK, 0};
}

static rv_reply consistent(struct view *v, const rv_calls *k,
                           struct view *views, uint8_t **text, uint32_t *len) {
    unsigned attempt;
    rv_reply result = poll(k, views);
    if (result.status != RV_OK)
        return result;
    for (attempt = 0; attempt < 3; ++attempt) {
        rv_reply observed;
        if (v->gone)
            return (rv_reply){RV_GONE, 0};
        v->dirty = 0;
        *text = NULL;
        result = snapshot(k, v->source, text, len);
        observed = poll(k, views);
        if (observed.status != RV_OK || v->dirty || v->gone) {
            free(*text);
            *text = NULL;
            v->dirty = 1;
            if (observed.status != RV_OK)
                return observed;
            continue;
        }
        if (result.status != RV_OK)
            v->dirty = 1;
        return result;
    }
    return (rv_reply){v->gone ? RV_GONE : RV_BUSY, 0};
}

static int equal(const uint8_t *a, uint32_t alen,
                 const uint8_t *b, uint32_t blen) {
    return alen == blen && (!alen || memcmp(a, b, alen) == 0);
}

static TSTree *parse_tree(struct view *v, const uint8_t *text, uint32_t len,
                     const TSTree *old) {
    TSParser *parser = ts_parser_new();
    TSTree *tree;
    if (!parser)
        return NULL;
    if (!ts_parser_set_language(parser, v->language)) {
        ts_parser_delete(parser);
        return NULL;
    }
    tree = ts_parser_parse_string(parser, old,
                                 text ? (const char *)text : "", len);
    ts_parser_delete(parser);
    return tree;
}

static TSTree *parse(struct view *v, const uint8_t *text, uint32_t len,
                     const TSTree *old) {
    enum perf_stage stage = old ? PERF_INCREMENTAL : PERF_FRESH;
    uint64_t start = perf_begin(stage);
    TSTree *tree = parse_tree(v, text, len, old);
    perf_end(stage, start, v, tree == NULL);
    return tree;
}

void view_free(struct view *v) {
    ts_tree_delete(v->tree);
    free(v->text);
    free(v->baseline);
    free(v->answer);
    free(v);
}

rv_reply view_new(const rv_calls *k, rv_rd source, const TSLanguage *language,
                  struct view *views, struct view **out) {
    struct view *v = calloc(1, sizeof *v);
    rv_reply result;
    if (!v)
        return (rv_reply){RV_NOSPACE, 0};
    v->language = language;
    v->source_rd = source;
    v->next = views;
    result = k->open(k->ctx, source, RV_READ);
    if (result.status != RV_OK) {
        view_free(v);
        return result;
    }
    v->source = result.value;
    result = view_watch(v, k);
    if (result.status == RV_OK)
        result = consistent(v, k, v, &v->text, &v->len);
    if (result.status == RV_OK) {
        v->tree = parse(v, v->text, v->len, NULL);
        if (!v->tree)
            result.status = RV_NOSPACE;
    }
    source_close(k, v->source);
    v->source = 0;
    v->fresh = 0;
    if (result.status != RV_OK) {
        view_free(v);
        return result;
    }
    v->generation = 1;
    *out = v;
    return result;
}

static TSPoint point(const uint8_t *text, uint32_t at) {
    TSPoint p = {0, 0};
    uint32_t i;
    for (i = 0; i < at; ++i) {
        if (text[i] == '\n') {
            ++p.row;
            p.column = 0;
        } else {
            ++p.column;
        }
    }
    return p;
}

static TSTree *replacement(struct view *v, const uint8_t *text, uint32_t len,
                           uint32_t at, uint32_t old_end, uint32_t new_end) {
    TSTree *old = NULL, *tree;
    if (!v->fresh) {
        TSInputEdit edit = {at, old_end, new_end, point(v->text, at),
                           point(v->text, old_end), point(text, new_end)};
        old = ts_tree_copy(v->tree);
        if (!old)
            return NULL;
        ts_tree_edit(old, &edit);
    }
    tree = parse(v, text, len, old);
    ts_tree_delete(old);
    return tree;
}

static rv_reply install(struct view *v, uint8_t *text, uint32_t len,
                        uint32_t at, uint32_t old_end, uint32_t new_end) {
    TSTree *tree;
    if (v->generation == UINT64_MAX)
        return (rv_reply){RV_NOSPACE, 0};
    tree = replacement(v, text, len, at, old_end, new_end);
    if (!tree)
        return (rv_reply){RV_NOSPACE, 0};
    ts_tree_delete(v->tree);
    free(v->text);
    v->tree = tree;
    v->text = text;
    v->len = len;
    v->fresh = 0;
    ++v->generation;
    return (rv_reply){RV_OK, 0};
}

static rv_reply adopt(struct view *v, uint8_t *text, uint32_t len) {
    uint32_t prefix = 0, suffix = 0;
    while (prefix < len && prefix < v->len && text[prefix] == v->text[prefix])
        ++prefix;
    while (prefix && prefix < len && (text[prefix] & 0xc0) == 0x80)
        --prefix;
    while (suffix < len - prefix && suffix < v->len - prefix &&
           text[len - suffix - 1] == v->text[v->len - suffix - 1])
        ++suffix;
    while (suffix && (text[len - suffix] & 0xc0) == 0x80)
        --suffix;
    return install(v, text, len, prefix, v->len - suffix, len - suffix);
}

static rv_reply refresh(struct view *v, struct view *views, const rv_calls *k) {
    uint8_t *text = NULL;
    uint32_t len;
    rv_reply result = poll(k, views);
    if (result.status != RV_OK)
        return result;
    if (v->gone)
        return (rv_reply){RV_GONE, 0};
    if (v->stale)
        return (rv_reply){RV_STALE, 0};
    if (!v->dirty)
        return (rv_reply){RV_OK, 0};
    result = consistent(v, k, views, &text, &len);
    if (result.status != RV_OK)
        return result;
    if (v->fresh && (equal(text, len, v->text, v->len) ||
        (v->baseline && equal(text, len, v->baseline, v->baseline_len)))) {
        TSTree *tree = parse(v, v->text, v->len, NULL);
        if (!tree) {
            free(text);
            v->dirty = 1;
            return (rv_reply){RV_NOSPACE, 0};
        }
        ts_tree_delete(v->tree);
        v->tree = tree;
        v->fresh = 0;
    }
    if (equal(text, len, v->text, v->len)) {
        free(v->baseline);
        v->baseline = NULL;
    } else if (v->baseline &&
               !equal(text, len, v->baseline, v->baseline_len)) {
        v->stale = 1;
        result.status = RV_STALE;
    } else if (!v->baseline) {
        result = adopt(v, text, len);
        if (result.status == RV_OK)
            return result;
    }
    free(text);
    if (result.status != RV_OK)
        v->dirty = 1;
    return result;
}

static int boundary(struct view *v, uint64_t at) {
    return at <= v->len &&
           (at == v->len || (v->text[at] & 0xc0) != 0x80);
}

static rv_reply edit(struct view *v, rv_bytes in, rv_bytes *out) {
    uint64_t base, at, len, next_len;
    uint32_t count;
    uint8_t *text, *baseline = NULL;
    rv_reply result;
    if (in.len < 28 || (count = get32(in.ptr + 24)) > EDIT_BYTES ||
        in.len - 28 != count || !utf8(in.ptr + 28, count))
        return (rv_reply){RV_INVALID, 0};
    base = get64(in.ptr); at = get64(in.ptr + 8); len = get64(in.ptr + 16);
    if (base != v->generation)
        return (rv_reply){RV_STALE, 0};
    if (at > v->len || len > v->len - at ||
        !boundary(v, at) || !boundary(v, at + len))
        return (rv_reply){RV_INVALID, 0};
    next_len = v->len - len + count;
    if (next_len > UINT32_MAX)
        return (rv_reply){RV_NOSPACE, 0};
    if (len == count && (!count || !memcmp(v->text + at, in.ptr + 28, count)))
        goto answer;
    text = malloc(next_len ? (size_t)next_len : 1);
    if (!text)
        return (rv_reply){RV_NOSPACE, 0};
    if (!v->baseline) {
        baseline = malloc(v->len ? v->len : 1);
        if (!baseline) {
            free(text);
            return (rv_reply){RV_NOSPACE, 0};
        }
        if (v->len)
            memcpy(baseline, v->text, v->len);
    }
    if (at)
        memcpy(text, v->text, (size_t)at);
    memcpy(text + at, in.ptr + 28, count);
    if (v->len - at - len)
        memcpy(text + at + count, v->text + at + len,
               (size_t)(v->len - at - len));
    result = install(v, text, (uint32_t)next_len, (uint32_t)at,
                     (uint32_t)(at + len), (uint32_t)at + count);
    if (result.status != RV_OK) {
        free(baseline);
        free(text);
        return result;
    }
    if (baseline) {
        v->baseline = baseline;
        v->baseline_len = (uint32_t)(next_len + len - count);
    }
    if (equal(v->baseline, v->baseline_len, v->text, v->len)) {
        free(v->baseline);
        v->baseline = NULL;
    }
answer:
    put64(v->answer, v->generation);
    *out = (rv_bytes){v->answer, 8};
    return (rv_reply){RV_OK, 0};
}

static int encloses(TSNode n, uint32_t at, uint32_t eof) {
    uint32_t start = ts_node_start_byte(n), end = ts_node_end_byte(n);
    return start <= at && (at < end || (at == eof && at == end) ||
                          (start == at && end == at && ts_node_is_missing(n)));
}

static rv_reply nodes(struct view *v, uint64_t at, rv_bytes *out) {
    TSNode chain[NODE_DEPTH], best = {0};
    TSTreeCursor cursor;
    uint32_t count = 0, i, best_depth = 0;
    size_t used = 12;
    if (at > v->len)
        return (rv_reply){RV_INVALID, 0};
    cursor = ts_tree_cursor_new(ts_tree_root_node(v->tree));
    for (;;) {
        TSNode n = ts_tree_cursor_current_node(&cursor);
        int candidate = ts_node_start_byte(n) <= at &&
                        ts_node_end_byte(n) >= at;
        if (candidate && encloses(n, (uint32_t)at, v->len)) {
            uint32_t depth = ts_tree_cursor_current_depth(&cursor);
            int missing = ts_node_is_missing(n);
            int best_missing = !ts_node_is_null(best) &&
                               ts_node_is_missing(best);
            if (ts_node_is_null(best) || (missing && !best_missing) ||
                (missing == best_missing && depth >= best_depth)) {
                best = n;
                best_depth = depth;
            }
        }
        /* Start one byte left so a missing node at the boundary survives. */
        if (candidate && (at == 0
            ? ts_tree_cursor_goto_first_child(&cursor)
            : ts_tree_cursor_goto_first_child_for_byte(&cursor,
                                                     (uint32_t)at - 1) >= 0))
            continue;
        while (!ts_tree_cursor_goto_next_sibling(&cursor) ||
               ts_node_start_byte(ts_tree_cursor_current_node(&cursor)) > at) {
            if (!ts_tree_cursor_goto_parent(&cursor))
                goto found;
        }
    }
found:
    ts_tree_cursor_delete(&cursor);
    for (; !ts_node_is_null(best); best = ts_node_parent(best)) {
        if (!encloses(best, (uint32_t)at, v->len))
            continue;
        if (count == NODE_DEPTH || strlen(ts_node_type(best)) > KIND_BYTES)
            return (rv_reply){RV_NOSPACE, 0};
        chain[count++] = best;
    }
    put64(v->answer, v->generation);
    put32(v->answer + 8, count);
    for (i = 0; i < count; ++i) {
        const char *kind = ts_node_type(chain[i]);
        uint32_t len = (uint32_t)strlen(kind);
        uint32_t start = ts_node_start_byte(chain[i]);
        put64(v->answer + used, start);
        put64(v->answer + used + 8, ts_node_end_byte(chain[i]) - start);
        put32(v->answer + used + 16, len);
        memcpy(v->answer + used + 20, kind, len);
        used += 20 + len;
    }
    *out = (rv_bytes){v->answer, used};
    return (rv_reply){RV_OK, 0};
}

rv_reply view_apply(struct view *v, struct view *views, const rv_calls *k,
                    uint16_t method,
                    rv_bytes in, rv_bytes *out) {
    rv_reply result = refresh(v, views, k);
    if (result.status != RV_OK)
        return result;
    if (method == 0)
        return in.len == 16
            ? query_tokens(v->query, v, get64(in.ptr), get64(in.ptr + 8), out)
            : (rv_reply){RV_INVALID, 0};
    if (!v->answer) {
        v->answer = malloc(12 + NODE_DEPTH * (20 + KIND_BYTES));
        if (!v->answer)
            return (rv_reply){RV_NOSPACE, 0};
    }
    if (method == 1)
        return in.len == 8 ? nodes(v, get64(in.ptr), out)
                           : (rv_reply){RV_INVALID, 0};
    return edit(v, in, out);
}
