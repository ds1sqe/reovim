/* Installed query projections and their application predicates. */
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "query.h"
#include "pattern.h"
#include "perf.h"
#include "forest.h"
#include "grammar.h"
#include "indent.h"
#include "work.h"

enum { QUERY_BYTES = 1048576, QUERY_FILES = 32, CAPTURES = 4096,
       NODE_DEPTH = 256, KIND_BYTES = 128, MATCH_LIMIT = 256, WORK = 1000000 };
enum query_kind { HIGHLIGHTS, INJECTIONS, OBJECTS, FOLDS, INDENTS, DECORATIONS };
enum operation { EQ, ANY_OF, CONTAINS, LUA_MATCH, VIM_MATCH, PARENT, ANCESTOR,
                 SET, PRIORITY, OFFSET, MIME, TRIM, KIND_EQ };
struct predicate {
    enum operation op;
    int negate;
    const TSQueryPredicateStep *args;
    uint32_t count;
    struct pattern *pattern;
    int offset[4];
    uint16_t priority;
    struct predicate *next;
};
struct query {
    char name[65];
    TSQuery *data;
    struct predicate **patterns;
    uint64_t before, after;
    int full_range, missing, rooted;
    enum query_kind kind;
    struct query *next;
    uint64_t job;
    int scheduling;
    const TSLanguage *language;
    char *dir;
    char error[256];
    atomic_int ready;
    int reported;
};
struct files {
    char names[QUERY_FILES][65];
    unsigned count;
    char *text;
    size_t len;
};
struct capture {
    uint32_t at, end;
    const char *kind;
    uint16_t priority;
};
static struct query *queries;
static const char *kinds[] = {
    "highlights", "injections", "textobjects", "folds", "indents",
    "decorations"
};
static const char *indent_kinds[] = {
    "indent.auto", "indent.begin", "indent.end", "indent.dedent",
    "indent.branch", "indent.ignore", "indent.align", "indent.zero"
};
static pthread_mutex_t work_lock = PTHREAD_MUTEX_INITIALIZER;

static int key(const char *s) {
    size_t i, len = strlen(s);
    if (!len || len > 64 || s[0] < 'a' || s[0] > 'z')
        return 0;
    for (i = 1; i < len; ++i)
        if (!((s[i] >= 'a' && s[i] <= 'z') ||
              (s[i] >= '0' && s[i] <= '9') || s[i] == '_'))
            return 0;
    return 1;
}

static int read_queries(struct files *f, const char *dir, const char *name,
                        unsigned depth, const char *kind, int *missing,
                        const char **error) {
    char path[8192], *text, *line;
    FILE *file;
    long size;
    unsigned i;
    if (!key(name) || depth == QUERY_FILES || f->count == QUERY_FILES) {
        *error = "invalid inheritance or query-file limit";
        return 0;
    }
    for (i = 0; i < depth; ++i)
        if (!strcmp(f->names[i], name)) {
            *error = "cyclic query inheritance";
            return 0;
        }
    strcpy(f->names[depth], name);
    ++f->count;
    snprintf(path, sizeof path, "%s/../queries/%s/%s.scm", dir, name, kind);
    file = fopen(path, "rb");
    if (!file) {
        if (errno == ENOENT && (depth || strcmp(kind, "highlights"))) {
            if (!depth) *missing = 1;
            return 1;
        }
        *error = "missing or unreadable query";
        return 0;
    }
    if (fseek(file, 0, SEEK_END) || (size = ftell(file)) < 0 ||
        size > QUERY_BYTES || (size_t)size > QUERY_BYTES - f->len ||
        fseek(file, 0, SEEK_SET)) {
        fclose(file);
        *error = "query byte limit or read failure";
        return 0;
    }
    text = malloc((size_t)size + 1);
    if (!text) { fclose(file); *error = "query allocation failed"; return 0; }
    if (fread(text, 1, (size_t)size, file) != (size_t)size) {
        fclose(file); free(text); *error = "query read failed"; return 0;
    }
    fclose(file);
    text[size] = 0;
    line = text;
    /* One installed site has one file per language; extends adds that file. */
    while (*line == ';') {
        char *end = strchr(line, '\n'), *s = line;
        size_t len = end ? (size_t)(end - line) : strlen(line);
        while (*s == ';' || *s == ' ' || *s == '\t')
            ++s;
        if (!strncmp(s, "inherits", 8)) {
            char parents[4096], *parent, *save;
            size_t n;
            s += 8;
            if (*s == ':') ++s;
            while (*s == ' ' || *s == '\t') ++s;
            n = len - (size_t)(s - line);
            if (n >= sizeof parents) {
                free(text); *error = "inheritance line limit"; return 0;
            }
            memcpy(parents, s, n); parents[n] = 0;
            for (parent = strtok_r(parents, ", \t\r", &save); parent;
                 parent = strtok_r(NULL, ", \t\r", &save)) {
                size_t plen = strlen(parent);
                if (parent[0] == '(' && plen > 2 && parent[plen - 1] == ')') {
                    if (depth) continue;
                    parent[plen - 1] = 0; ++parent;
                }
                if (!strcmp(parent, name)) continue;
                if (!read_queries(f, dir, parent, depth + 1, kind, missing, error)) {
                    free(text); return 0;
                }
            }
        }
        if (!end) break;
        line = end + 1;
    }
    if ((size_t)size + 1 > QUERY_BYTES - f->len) {
        free(text); *error = "combined query byte limit"; return 0;
    }
    memcpy(f->text + f->len, text, (size_t)size);
    f->len += (size_t)size;
    f->text[f->len++] = '\n';
    free(text);
    return 1;
}

static const char *string(const struct query *q, TSQueryPredicateStep s) {
    uint32_t len;
    return ts_query_string_value_for_id(q->data, s.value_id, &len);
}

static int integer(const struct query *q, TSQueryPredicateStep s, int *out) {
    const char *text;
    char *end;
    long value;
    if (s.type != TSQueryPredicateStepTypeString) return 0;
    text = string(q, s);
    errno = 0;
    value = strtol(text, &end, 10);
    if (errno || !*text || *end || value < INT_MIN || value > INT_MAX)
        return 0;
    *out = (int)value;
    return 1;
}

static int validate(struct query *q, struct predicate *p, const char **error) {
    const char *name = string(q, p->args[0]), *base = name;
    uint32_t i;
    if (!strncmp(base, "not-", 4)) { p->negate = 1; base += 4; }
    if (!strcmp(base, "eq?")) p->op = EQ;
    else if (!strcmp(base, "any-of?")) p->op = ANY_OF;
    else if (!strcmp(base, "contains?")) p->op = CONTAINS;
    else if (!strcmp(base, "lua-match?")) p->op = LUA_MATCH;
    else if (!strcmp(base, "match?")) p->op = VIM_MATCH;
    else if (!strcmp(base, "has-parent?")) p->op = PARENT;
    else if (!strcmp(base, "has-ancestor?")) p->op = ANCESTOR;
    else if (q->kind == INDENTS && !strcmp(base, "kind-eq?")) p->op = KIND_EQ;
    else if (!strcmp(name, "set!")) p->op = SET;
    else if (!strcmp(name, "offset!")) p->op = OFFSET;
    else if (q->kind == FOLDS && !strcmp(name, "trim!")) p->op = TRIM;
    else if (q->kind == INJECTIONS && !strcmp(name, "gsub!")) p->op = MIME;
    else { *error = name; return 0; }
    *error = "invalid predicate/directive arguments";
    if (p->op == MIME) {
        uint32_t len;
        const char *capture;
        if (q->kind != INJECTIONS || p->count != 4 ||
            p->args[1].type != TSQueryPredicateStepTypeCapture ||
            p->args[2].type != TSQueryPredicateStepTypeString ||
            p->args[3].type != TSQueryPredicateStepTypeString) return 0;
        capture = ts_query_capture_name_for_id(q->data,
                                               p->args[1].value_id, &len);
        return !strcmp(capture, "injection.language") &&
            !strcmp(string(q, p->args[2]), "(.+)/(.+)") &&
            !strcmp(string(q, p->args[3]), "%2");
    }
    if (p->op == SET) {
        unsigned at = p->count > 1 &&
            p->args[1].type == TSQueryPredicateStepTypeCapture ? 2 : 1;
        int value;
        if (p->count < at + 1 || p->count > at + 2 ||
            p->args[at].type != TSQueryPredicateStepTypeString) return 0;
        if (q->kind == INJECTIONS) {
            const char *key = string(q, p->args[at]);
            if (at != 1) return 0;
            if (!strcmp(key, "injection.language"))
                return p->count == 3 &&
                    p->args[2].type == TSQueryPredicateStepTypeString &&
                    strlen(string(q, p->args[2])) <= 64;
            return p->count == 2 &&
                (!strcmp(key, "injection.self") ||
                 !strcmp(key, "injection.combined") ||
                 !strcmp(key, "injection.include-children"));
        }
        if (q->kind == INDENTS) {
            const char *key = string(q, p->args[at]);
            if (at != 1) return 0;
            if (!strcmp(key, "indent.immediate") ||
                !strcmp(key, "indent.start_at_same_line") ||
                !strcmp(key, "indent.avoid_last_matching_next"))
                return p->count == 2 ||
                    p->args[2].type == TSQueryPredicateStepTypeString;
            if (!strcmp(key, "indent.increment"))
                return p->count == 3 && integer(q, p->args[2], &value);
            return p->count == 3 &&
                p->args[2].type == TSQueryPredicateStepTypeString &&
                (!strcmp(key, "indent.open_delimiter") ||
                 !strcmp(key, "indent.close_delimiter"));
        }
        /* shortcut: conceal/URL is omitted, add with Markdown contracts. */
        if (strcmp(string(q, p->args[at]), "priority")) return 1;
        *error = "invalid capture priority";
        if (p->count != at + 2 ||
            !integer(q, p->args[at + 1], &value) ||
            value < 0 || value > UINT16_MAX) return 0;
        p->op = PRIORITY;
        p->priority = (uint16_t)value;
        return 1;
    }
    if (p->op == TRIM) {
        uint32_t len;
        if (p->count != 2 || p->args[1].type != TSQueryPredicateStepTypeCapture)
            return 0;
        return !strcmp(ts_query_capture_name_for_id(q->data,
                        p->args[1].value_id, &len), "fold");
    }
    if (p->count < 3 || p->args[1].type != TSQueryPredicateStepTypeCapture)
        return 0;
    if (p->op == OFFSET) {
        if (p->count != 6) return 0;
        for (i = 0; i < 4; ++i)
            if (!integer(q, p->args[i + 2], &p->offset[i])) return 0;
        if (p->offset[0] || p->offset[2]) q->full_range = 1;
        if (p->offset[1] < 0 && (uint64_t)-(int64_t)p->offset[1] > q->after)
            q->after = (uint64_t)-(int64_t)p->offset[1];
        if (p->offset[3] > 0 && (uint64_t)p->offset[3] > q->before)
            q->before = (uint64_t)p->offset[3];
        return 1;
    }
    if (p->op == EQ)
        return p->count == 3;
    for (i = 2; i < p->count; ++i)
        if (p->args[i].type != TSQueryPredicateStepTypeString) return 0;
    if (p->op != LUA_MATCH && p->op != VIM_MATCH) return 1;
    if (p->count != 3) return 0;
    p->pattern = malloc(sizeof *p->pattern);
    *error = "unsupported Lua/Vim pattern or allocation failed";
    return p->pattern && pattern_compile(p->pattern, string(q, p->args[2]),
                                         p->op == LUA_MATCH);
}

static void clear(struct query *q) {
    uint32_t i;
    if (q->patterns)
        for (i = 0; i < ts_query_pattern_count(q->data); ++i) {
            struct predicate *p = q->patterns[i];
            while (p) {
                struct predicate *next = p->next;
                free(p->pattern); free(p); p = next;
            }
        }
    free(q->patterns); q->patterns = NULL;
    ts_query_delete(q->data); q->data = NULL;
}

static int compile(struct query *q, const TSLanguage *language,
                   struct files *f, const char **error) {
    uint32_t at, i;
    TSQueryError kind;
    q->data = ts_query_new(language, f->text, (uint32_t)f->len, &at, &kind);
    *error = "tree-sitter rejected query";
    if (!q->data) return 0;
    if (q->kind == INDENTS) {
        for (i = 0; i < ts_query_capture_count(q->data); ++i) {
            uint32_t len, kind;
            const char *name = ts_query_capture_name_for_id(q->data, i, &len);
            if (*name == '_') continue;
            for (kind = 0; kind < IND_KINDS; ++kind)
                if (!strcmp(name, indent_kinds[kind])) break;
            *error = "unknown indent capture";
            if (kind == IND_KINDS) return 0;
        }
    }
    *error = "embedded NUL in query string";
    for (i = 0; i < ts_query_string_count(q->data); ++i) {
        uint32_t len;
        const char *value = ts_query_string_value_for_id(q->data, i, &len);
        if (memchr(value, 0, len)) return 0;
    }
    q->patterns = calloc(ts_query_pattern_count(q->data) + 1,
                         sizeof *q->patterns);
    *error = "query allocation failed";
    if (!q->patterns) return 0;
    q->rooted = 1;
    for (i = 0; i < ts_query_pattern_count(q->data); ++i) {
        if (!ts_query_is_pattern_rooted(q->data, i)) q->rooted = 0;
        uint32_t count, start = 0, j;
        const TSQueryPredicateStep *steps =
            ts_query_predicates_for_pattern(q->data, i, &count);
        struct predicate **tail = &q->patterns[i];
        for (j = 0; j < count; ++j) {
            struct predicate *p;
            if (steps[j].type != TSQueryPredicateStepTypeDone) continue;
            p = calloc(1, sizeof *p);
            if (!p) return 0;
            *tail = p; tail = &p->next;
            p->args = steps + start; p->count = j - start; start = j + 1;
            if (!p->count ||
                p->args[0].type != TSQueryPredicateStepTypeString ||
                !validate(q, p, error))
                return 0;
        }
    }
    return 1;
}

static void prepared(struct query *q) {
    struct files f = {0};
    const char *error = "query allocation failed";
    f.text = malloc(QUERY_BYTES);
    if (!f.text || !read_queries(&f, q->dir, q->name, 0,
            kinds[q->kind], &q->missing, &error) ||
        !compile(q, q->language, &f, &error)) {
        /* Errors can borrow query strings; retain them before freeing. */
        snprintf(q->error, sizeof q->error, "%s", error);
        clear(q);
    }
    free(f.text);
    free(q->dir); q->dir = NULL;
    atomic_store_explicit(&q->ready, 1, memory_order_release);
}

struct compiling {
    struct query *query;
    atomic_int cancelled;
};

static rv_reply compile_work(void *data) {
    struct compiling *work = data;
    if (!atomic_load_explicit(&work->cancelled, memory_order_acquire))
        prepared(work->query);
    return (rv_reply){RV_OK, 0};
}

static void compile_cancel(void *data) {
    struct compiling *work = data;
    atomic_store_explicit(&work->cancelled, 1, memory_order_release);
}

static void compile_drop(void *data) { free(data); }

static void refused(struct query *q, uint32_t status) {
    if (status == RV_NOSPACE || status == RV_BUSY) return;
    strcpy(q->error, "hosted query work unavailable");
    atomic_store_explicit(&q->ready, 1, memory_order_release);
}

static void queued(struct query *q) {
    struct compiling *task;
    rv_reply result;
    pthread_mutex_lock(&work_lock);
    if (q->job || q->scheduling || atomic_load_explicit(&q->ready,
                                                       memory_order_acquire)) {
        pthread_mutex_unlock(&work_lock);
        return;
    }
    q->scheduling = 1;
    pthread_mutex_unlock(&work_lock);
    task = malloc(sizeof *task);
    if (task) {
        task->query = q;
        atomic_init(&task->cancelled, 0);
        rv_owned_work work = {task, QUERY_BYTES, compile_work,
                              compile_cancel, compile_drop};
        result = work_start(&work);
        if (result.status != RV_OK) free(task);
    } else result = (rv_reply){RV_NOSPACE, 0};
    pthread_mutex_lock(&work_lock);
    q->scheduling = 0;
    if (result.status == RV_OK) q->job = result.value;
    else refused(q, result.status);
    pthread_mutex_unlock(&work_lock);
}

static struct query *known(const char *name, enum query_kind kind) {
    struct query *q;
    for (q = queries; q; q = q->next)
        if (!strcmp(q->name, name) && q->kind == kind) return q;
    return NULL;
}

static struct query *load(const rv_calls *k, const char *dir, const char *name,
                          const TSLanguage *language, enum query_kind kind) {
    struct query *q, *before;
    (void)k;
    pthread_mutex_lock(&work_lock);
    before = known(name, kind);
    pthread_mutex_unlock(&work_lock);
    if (before) return before;
    q = calloc(1, sizeof *q);
    if (!q) return NULL;
    atomic_init(&q->ready, 0);
    strcpy(q->name, name);
    q->kind = kind; q->language = language;
    q->dir = strdup(dir);
    if (!q->dir) {
        strcpy(q->error, "query allocation failed");
        atomic_store_explicit(&q->ready, 1, memory_order_release);
    }
    pthread_mutex_lock(&work_lock);
    before = known(name, kind);
    if (!before) { q->next = queries; queries = q; }
    pthread_mutex_unlock(&work_lock);
    if (before) { free(q->dir); free(q); return before; }
    queued(q);
    return q;
}

static void reaped(struct query *q) {
    uint64_t job;
    pthread_mutex_lock(&work_lock);
    job = q->job; q->job = 0;
    pthread_mutex_unlock(&work_lock);
    work_release(job);
}

int query_status(struct query *q, const rv_calls *k) {
    int report = 0;
    if (!q) return RV_NOSPACE;
    if (!atomic_load_explicit(&q->ready, memory_order_acquire)) queued(q);
    if (!atomic_load_explicit(&q->ready, memory_order_acquire))
        return RV_PENDING;
    reaped(q);
    if (!q->error[0]) return RV_OK;
    pthread_mutex_lock(&work_lock);
    if (k && !q->reported) { q->reported = 1; report = 1; }
    pthread_mutex_unlock(&work_lock);
    if (report)
        syntax_query_warning(k, q->name, kinds[q->kind], q->error);
    return RV_UNSUPPORTED;
}

void query_warnings(const rv_calls *k) {
    struct query *q;
    pthread_mutex_lock(&work_lock);
    for (q = queries; q; q = q->next)
        if (atomic_load_explicit(&q->ready, memory_order_acquire) &&
            q->error[0] && !q->reported) break;
    pthread_mutex_unlock(&work_lock);
    if (q) (void)query_status(q, k);
}

struct query *query_load(const rv_calls *k, const char *dir, const char *name,
                         const TSLanguage *language) {
    return load(k, dir, name, language, HIGHLIGHTS);
}

struct query *query_injection_load(const rv_calls *k, const char *dir,
                                   const char *name,
                                   const TSLanguage *language) {
    return load(k, dir, name, language, INJECTIONS);
}

struct query *query_object_load(const rv_calls *k, const char *dir,
                                const char *name, const TSLanguage *language) {
    return load(k, dir, name, language, OBJECTS);
}

struct query *query_fold_load(const rv_calls *k, const char *dir,
                              const char *name, const TSLanguage *language) {
    return load(k, dir, name, language, FOLDS);
}

struct query *query_indent_load(const rv_calls *k, const char *dir,
                                const char *name, const TSLanguage *language) {
    return load(k, dir, name, language, INDENTS);
}

struct query *query_decoration_load(const rv_calls *k, const char *dir,
                                    const char *name,
                                    const TSLanguage *language) {
    return load(k, dir, name, language, DECORATIONS);
}

void query_stop(void) {
    /* The native binding finalizes only after every owned job has ended. */
    while (queries) {
        struct query *next = queries->next;
        work_release(queries->job);
        clear(queries); free(queries->dir); free(queries); queries = next;
    }
}

static int spend(unsigned *budget, size_t n) {
    if (n >= *budget) { *budget = 0; return 0; }
    *budget -= (unsigned)n;
    return 1;
}

static int node_equal(struct view *v, TSNode n, const char *s,
                      unsigned *budget) {
    uint32_t at = ts_node_start_byte(n), len = ts_node_end_byte(n) - at;
    size_t size = strlen(s);
    return spend(budget, len + size + 1) && len == size &&
           (!len || !memcmp(v->text + at, s, len));
}

static int contains(struct view *v, TSNode n, const char *s,
                    unsigned *budget) {
    uint32_t at = ts_node_start_byte(n), len = ts_node_end_byte(n) - at;
    size_t size = strlen(s), i;
    if (!spend(budget, size + 1) || size > len) return 0;
    for (i = 0; i <= len - size; ++i) {
        if (!spend(budget, size + 1)) return 0;
        if (!size || !memcmp(v->text + at + i, s, size)) return 1;
    }
    return 0;
}

static int node_test(struct query *q, struct view *v, struct predicate *p,
                     TSNode node, const TSQueryMatch *m, unsigned *budget) {
    uint32_t j;
    if (p->op == KIND_EQ) {
        const char *type = ts_node_type(node);
        for (j = 2; j < p->count; ++j) {
            const char *wanted = string(q, p->args[j]);
            if (!spend(budget, strlen(type) + strlen(wanted) + 1)) return 0;
            if (!strcmp(type, wanted)) return 1;
        }
        return 0;
    }
    if (p->op == LUA_MATCH || p->op == VIM_MATCH) {
        uint32_t at = ts_node_start_byte(node);
        return pattern_find(p->pattern, v->text + at,
                            ts_node_end_byte(node) - at, budget);
    }
    if (p->op == EQ && p->args[2].type == TSQueryPredicateStepTypeCapture) {
        for (j = 0; j < m->capture_count; ++j)
            if (m->captures[j].index == p->args[2].value_id) {
                TSNode other = m->captures[j].node;
                uint32_t at = ts_node_start_byte(node);
                uint32_t len = ts_node_end_byte(node) - at;
                return spend(budget, (size_t)len + 1) &&
                    len == ts_node_end_byte(other) -
                           ts_node_start_byte(other) &&
                    (!len || !memcmp(v->text + at,
                        v->text + ts_node_start_byte(other), len));
            }
        return 0;
    }
    if (p->op == PARENT || p->op == ANCESTOR) {
        for (node = ts_node_parent(node); !ts_node_is_null(node);
             node = ts_node_parent(node)) {
            for (j = 2; j < p->count; ++j) {
                if (!spend(budget, strlen(ts_node_type(node)) +
                           strlen(string(q, p->args[j])) + 1)) return 0;
                if (!strcmp(ts_node_type(node), string(q, p->args[j])))
                    return 1;
            }
            if (p->op == PARENT) break;
        }
        return 0;
    }
    for (j = 2; j < p->count; ++j) {
        int yes = p->op == CONTAINS
            ? contains(v, node, string(q, p->args[j]), budget)
            : node_equal(v, node, string(q, p->args[j]), budget);
        if (p->op == ANY_OF && yes) return 1;
        if (p->op != ANY_OF && !yes) return 0;
    }
    return p->op != ANY_OF;
}

static int accepted(struct query *q, struct view *v, const TSQueryMatch *m,
                    unsigned *budget) {
    struct predicate *p;
    for (p = q->patterns[m->pattern_index]; p; p = p->next) {
        uint32_t i;
        int seen = 0, yes = 1;
        int any = p->op == ANY_OF || p->op == PARENT || p->op == ANCESTOR;
        if (!spend(budget, 1)) return 0;
        if (p->op == SET || p->op == PRIORITY || p->op == OFFSET ||
            p->op == MIME || p->op == TRIM) continue;
        for (i = 0; i < m->capture_count; ++i) {
            int result;
            if (!spend(budget, 1)) return 0;
            if (m->captures[i].index != p->args[1].value_id) continue;
            seen = 1;
            result = node_test(q, v, p, m->captures[i].node, m, budget);
            yes = result;
            if (result == any) break;
        }
        if (!seen) yes = 1;
        if (yes == p->negate) return 0;
    }
    return *budget != 0;
}

static int point_byte(struct view *v, TSPoint point, int rows, int cols,
                      uint32_t *out, unsigned *budget) {
    int64_t row = (int64_t)point.row + rows;
    int64_t col = (int64_t)point.column + cols;
    uint32_t at = 0;
    if (row < 0 || col < 0) return 0;
    while (row && at < v->len) {
        if (!spend(budget, 1)) return 0;
        if (v->text[at++] == '\n') --row;
    }
    if (row || col > v->len - at) return 0;
    *out = at + (uint32_t)col;
    return 1;
}

static void trim_capture(struct view *v, TSNode node, struct capture *out,
                           unsigned *budget) {
    uint32_t at = ts_node_start_byte(node), end = ts_node_end_byte(node);
    TSPoint start = ts_node_start_point(node), stop = ts_node_end_point(node);
    uint32_t row = stop.row;
    int trimmed = 0;
    for (;;) {
        uint32_t from = end;
        int blank = 1;
        while (from > at && v->text[from - 1] != '\n') {
            uint8_t c;
            if (!spend(budget, 1)) return;
            c = v->text[--from];
            if (!(c == ' ' || (c >= 9 && c <= 13))) blank = 0;
        }
        if (!blank) {
            uint32_t col = trimmed ? end - from : stop.column;
            if (row > start.row || (row == start.row && col >= start.column)) {
                out->at = at;
                out->end = trimmed && row == start.row
                    ? end - start.column : end;
            }
            return;
        }
        /* An all-blank node produces an invalid trimmed range in Neovim. */
        if (from == at) return;
        end = from - 1;
        --row;
        trimmed = 1;
    }
}

static void capture_metadata(struct query *q, struct view *v,
                          const TSQueryMatch *m,
                          TSQueryCapture cap, struct capture *out,
                          unsigned *budget) {
    struct predicate *p;
    int match_priority = -1, capture_priority = -1;
    out->priority = 100;
    out->at = ts_node_start_byte(cap.node);
    out->end = ts_node_end_byte(cap.node);
    for (p = q->patterns[m->pattern_index]; p; p = p->next) {
        uint32_t at, end;
        if (!spend(budget, 1)) return;
        if (p->op == PRIORITY) {
            if (p->args[1].type == TSQueryPredicateStepTypeString)
                match_priority = p->priority;
            else if (p->args[1].value_id == cap.index)
                capture_priority = p->priority;
            continue;
        }
        if (p->op == TRIM && p->args[1].value_id == cap.index) {
            trim_capture(v, cap.node, out, budget);
            continue;
        }
        if (p->op != OFFSET || p->args[1].value_id != cap.index) continue;
        if (point_byte(v, ts_node_start_point(cap.node), p->offset[0],
                       p->offset[1], &at, budget) &&
            point_byte(v, ts_node_end_point(cap.node), p->offset[2],
                       p->offset[3], &end, budget) && at <= end) {
            out->at = at; out->end = end;
        }
    }
    if (match_priority >= 0) out->priority = (uint16_t)match_priority;
    else if (capture_priority >= 0) out->priority = (uint16_t)capture_priority;
}

static int order(const void *a, const void *b) {
    const struct capture *x = a, *y = b;
    if (x->at != y->at) return x->at < y->at ? -1 : 1;
    if (x->end != y->end) return x->end > y->end ? -1 : 1;
    return strcmp(x->kind, y->kind);
}

static void put(uint8_t *p, uint64_t n, unsigned bytes) {
    unsigned i;
    for (i = 0; i < bytes; ++i) p[i] = (uint8_t)(n >> (8 * i));
}

static bool progress(TSQueryCursorState *state) {
    unsigned *budget = state->payload;
    return !spend(budget, 1000);
}

static rv_reply collect(struct query *q, struct view *v,
                         const struct parsed *tree, uint64_t from, uint64_t to,
                         struct capture *captures, uint32_t *count,
                         unsigned *budget) {
    TSQueryCursor *cursor;
    TSQueryMatch match;
    uint32_t i;
    TSQueryCursorOptions options = {budget, progress};
    rv_reply result = {RV_OK, 0};
    if (!q || !q->data) return (rv_reply){RV_UNSUPPORTED, 0};
    cursor = ts_query_cursor_new();
    if (!cursor) return (rv_reply){RV_NOSPACE, 0};
    ts_query_cursor_set_match_limit(cursor, MATCH_LIMIT);
    ts_query_cursor_set_byte_range(cursor,
        q->full_range || from < q->before ? 0 : (uint32_t)(from - q->before),
        q->full_range || to + q->after > v->len
            ? v->len : (uint32_t)(to + q->after));
    ts_query_cursor_exec_with_options(cursor, q->data,
                                     ts_tree_root_node(tree->tree), &options);
    while (from != to && ts_query_cursor_next_match(cursor, &match)) {
        if (!spend(budget, 1)) break;
        if (!accepted(q, v, &match, budget)) continue;
        for (i = 0; i < match.capture_count; ++i) {
            struct capture capture;
            uint32_t len, r;
            const char *name = ts_query_capture_name_for_id(q->data,
                                       match.captures[i].index, &len);
            if (!spend(budget, 1)) break;
            if (*name == '_') continue;
            capture.kind = name;
            capture_metadata(q, v, &match, match.captures[i], &capture,
                             budget);
            for (r = 0; r < (tree->count ? tree->count : 1); ++r) {
                struct capture clipped = capture;
                if (!spend(budget, 1)) break;
                if (tree->count) {
                    TSRange bound = tree->ranges[r];
                    if (clipped.at < bound.start_byte) clipped.at = bound.start_byte;
                    if (clipped.end > bound.end_byte) clipped.end = bound.end_byte;
                }
                if (clipped.at >= clipped.end || clipped.at >= to ||
                    clipped.end <= from) continue;
                if (*count == CAPTURES || len > KIND_BYTES) {
                    result.status = RV_NOSPACE; goto done;
                }
                captures[(*count)++] = clipped;
            }
        }
    }
    if (!*budget || ts_query_cursor_did_exceed_match_limit(cursor))
        result.status = RV_NOSPACE;
done:
    ts_query_cursor_delete(cursor);
    return result;
}

static int in_viewport(const struct parsed *tree, uint64_t from, uint64_t to) {
    uint32_t r;
    for (r = 0; r < tree->count; ++r)
        if (tree->ranges[r].start_byte < to && tree->ranges[r].end_byte > from)
            return 1;
    return 0;
}

static rv_reply tokens(struct view *v, const rv_calls *k,
                         uint64_t from, uint64_t to,
                        rv_bytes *out) {
    struct capture *captures;
    uint32_t count = 0, i;
    unsigned budget = WORK;
    const size_t header = 8 + 4, trailer = 1;
    size_t used = header;
    int settled = !v->unsettled;
    rv_reply result = {RV_OK, 0};
    if (from > to || to > v->len) return (rv_reply){RV_INVALID, 0};
    captures = malloc(CAPTURES * sizeof *captures);
    if (!captures) return (rv_reply){RV_NOSPACE, 0};
    for (i = 0; v->forest && i < v->forest->count; ++i) {
        const struct parsed *tree = &v->forest->trees[i];
        if (i && !in_viewport(tree, from, to)) continue;
        result.status = query_status(tree->grammar->highlights, k);
        if (result.status == RV_PENDING) {
            settled = 0;
            result.status = RV_OK;
            continue;
        }
        if (result.status != RV_OK) goto done;
        result = collect(tree->grammar->highlights, v, tree, from, to,
                         captures, &count, &budget);
        if (result.status != RV_OK) goto done;
    }
    qsort(captures, count, sizeof *captures, order);
    if (!view_answer(v, header + trailer +
                        (size_t)(count < NODE_DEPTH ? NODE_DEPTH : count)
                        * (24 + KIND_BYTES))) {
        result.status = RV_NOSPACE;
        goto done;
    }
    put(v->answer, v->generation, 8); put(v->answer + 8, count, 4);
    for (i = 0; i < count; ++i) {
        struct capture c = captures[i];
        size_t len = strlen(c.kind);
        put(v->answer + used, c.at, 8);
        put(v->answer + used + 8, c.end - c.at, 8);
        put(v->answer + used + 16, len, 4);
        memcpy(v->answer + used + 20, c.kind, len);
        put(v->answer + used + 20 + len, c.priority, 4);
        used += 24 + len;
    }
    v->answer[used++] = (uint8_t)settled;
    *out = (rv_bytes){v->answer, used};
    perf_token(v, settled);
done:
    free(captures);
    return result;
}

rv_reply query_tokens(struct view *v, const rv_calls *k, uint64_t from,
                       uint64_t to, rv_bytes *out) {
    uint64_t start = perf_begin(PERF_QUERY);
    rv_reply result = tokens(v, k, from, to, out);
    perf_end(PERF_QUERY, start, v, result.status != RV_OK);
    return result;
}

static rv_reply group_match(struct query *q, struct view *v,
                              const TSQueryMatch *match, struct capture *parts,
                              struct capture *objects, uint32_t *count,
                              uint64_t from, uint64_t to, unsigned *budget) {
    uint32_t i, used = 0;
    for (i = 0; i < match->capture_count; ++i) {
        struct capture capture;
        uint32_t len, at;
        const char *name = ts_query_capture_name_for_id(q->data,
            match->captures[i].index, &len);
        if (!spend(budget, 1)) return (rv_reply){RV_NOSPACE, 0};
        if (*name == '_' || (q->kind == FOLDS && strcmp(name, "fold")))
            continue;
        capture_metadata(q, v, match, match->captures[i], &capture, budget);
        capture.kind = name;
        for (at = 0; at < used; ++at) {
            if (!spend(budget, 1)) return (rv_reply){RV_NOSPACE, 0};
            if (!strcmp(parts[at].kind, name)) break;
        }
        if (at == used) {
            if (used == CAPTURES) return (rv_reply){RV_NOSPACE, 0};
            parts[used++] = capture;
        } else if (q->kind == FOLDS) {
            struct predicate *p;
            for (p = q->patterns[match->pattern_index]; p; p = p->next)
                if (p->op == TRIM &&
                    p->args[1].value_id == match->captures[i].index)
                    return (rv_reply){RV_UNSUPPORTED, 0};
            parts[at].end = capture.end;
        } else {
            if (capture.at < parts[at].at) parts[at].at = capture.at;
            if (capture.end > parts[at].end) parts[at].end = capture.end;
        }
    }
    for (i = 0; i < used; ++i) {
        struct capture capture = parts[i];
        if (!spend(budget, 1)) return (rv_reply){RV_NOSPACE, 0};
        if (capture.at >= capture.end || capture.at >= to ||
            capture.end <= from)
            continue;
        if (*count == CAPTURES || strlen(capture.kind) > KIND_BYTES)
            return (rv_reply){RV_NOSPACE, 0};
        objects[(*count)++] = capture;
    }
    return (rv_reply){RV_OK, 0};
}

static int next_match(struct query *, TSQueryCursor *, TSTreeCursor *, int,
                      TSQueryCursorOptions *, unsigned *, int *, uint32_t,
                      uint32_t, TSQueryMatch *, uint64_t);

static rv_reply collect_groups(struct query *q, struct view *v,
                                 const struct parsed *tree,
                                 uint64_t from, uint64_t to,
                                 struct capture *parts, struct capture *objects,
                                 uint32_t *count, unsigned *budget) {
    TSQueryCursor *cursor;
    TSQueryMatch match;
    TSTreeCursor walk = ts_tree_cursor_new(ts_tree_root_node(tree->tree));
    uint32_t begin = q->full_range || from < q->before
        ? 0 : (uint32_t)(from - q->before);
    uint32_t end = q->full_range || to + q->after > v->len
        ? v->len : (uint32_t)(to + q->after);
    int limited = 0;
    TSQueryCursorOptions options = {budget, progress};
    rv_reply result = {RV_OK, 0};
    cursor = ts_query_cursor_new();
    if (!cursor) {
        ts_tree_cursor_delete(&walk); return (rv_reply){RV_NOSPACE, 0};
    }
    ts_query_cursor_set_match_limit(cursor, MATCH_LIMIT);
    ts_query_cursor_set_byte_range(cursor, begin, end);
    /* Rooted starts retain whole aggregates, including gaps, without
       searching unrelated branches or long repetition ancestors. */
    if (q->rooted) ts_query_cursor_set_max_start_depth(cursor, 0);
    ts_query_cursor_exec_with_options(cursor, q->data,
        ts_tree_root_node(tree->tree), &options);
    while (from != to && next_match(q, cursor, &walk, q->rooted, &options,
            budget, &limited, begin, end, &match, 0) == 1) {
        if (!spend(budget, 1)) break;
        if (!accepted(q, v, &match, budget)) continue;
        result = group_match(q, v, &match, parts, objects, count,
                                from, to, budget);
        if (result.status != RV_OK) break;
    }
    if (!*budget || limited)
        result.status = RV_NOSPACE;
    ts_query_cursor_delete(cursor);
    ts_tree_cursor_delete(&walk);
    return result;
}

static rv_reply objects(struct view *v, const rv_calls *k,
                         uint64_t from, uint64_t to, rv_bytes *out) {
    struct capture *items = NULL, *parts = NULL;
    uint32_t count = 0, i;
    unsigned budget = WORK, available = 0;
    size_t used = 12;
    rv_reply result = {RV_NOSPACE, 0};
    if (from > to || to > v->len) return (rv_reply){RV_INVALID, 0};
    items = malloc(CAPTURES * sizeof *items);
    parts = malloc(CAPTURES * sizeof *parts);
    if (!items || !parts) goto done;
    for (i = 0; v->forest && i < v->forest->count; ++i) {
        const struct parsed *tree = &v->forest->trees[i];
        struct query *q;
        TSNode root = ts_tree_root_node(tree->tree);
        if (i && (ts_node_start_byte(root) >= to ||
                  ts_node_end_byte(root) <= from)) continue;
        q = grammar_objects(k, tree->grammar);
        result.status = query_status(q, k);
        if (result.status == RV_PENDING) result.status = RV_BUSY;
        if (result.status != RV_OK) goto done;
        if (q->missing) continue;
        ++available;
        result = collect_groups(q, v, tree, from, to, parts, items,
                                   &count, &budget);
        if (result.status != RV_OK) goto done;
    }
    if (!available) { result.status = RV_UNSUPPORTED; goto done; }
    qsort(items, count, sizeof *items, order);
    if (!view_answer(v, 12 + (size_t)(count < NODE_DEPTH ? NODE_DEPTH : count)
                           * (20 + KIND_BYTES))) {
        result.status = RV_NOSPACE;
        goto done;
    }
    put(v->answer, v->generation, 8); put(v->answer + 8, count, 4);
    for (i = 0; i < count; ++i) {
        struct capture capture = items[i];
        size_t len = strlen(capture.kind);
        put(v->answer + used, capture.at, 8);
        put(v->answer + used + 8, capture.end - capture.at, 8);
        put(v->answer + used + 16, len, 4);
        memcpy(v->answer + used + 20, capture.kind, len);
        used += 20 + len;
    }
    *out = (rv_bytes){v->answer, used};
    result.status = RV_OK;
done:
    free(items); free(parts);
    return result;
}

rv_reply query_objects(struct view *v, const rv_calls *k,
                         uint64_t from, uint64_t to, rv_bytes *out) {
    uint64_t start = perf_begin(PERF_QUERY);
    rv_reply result = objects(v, k, from, to, out);
    perf_end(PERF_QUERY, start, v, result.status != RV_OK);
    return result;
}

struct projection {
    struct capture *items, *parts, *saved;
    TSQueryCursor *cursor;
    TSTreeCursor walk;
    TSQueryCursorOptions options;
    struct query *query;
    enum query_kind kind;
    unsigned budget, tree;
    uint32_t count, base, status, saved_count;
    uint64_t from, to, saved_from, saved_to;
    uint32_t walk_from, walk_to;
    uint32_t errors[FOREST_TREES + 1];
    unsigned char present[FOREST_TREES + 1];
    int limited, ready, published, has_saved;
};

static int projection_tree_intersects(struct view *v, unsigned i,
                                       uint64_t from, uint64_t to) {
    TSNode root = ts_tree_root_node(v->forest->trees[i].tree);
    return !i || (ts_node_start_byte(root) < to &&
                  ts_node_end_byte(root) > from);
}

static void projection_cursor_close(struct projection *state) {
    if (!state->cursor) return;
    ts_query_cursor_delete(state->cursor);
    ts_tree_cursor_delete(&state->walk);
    state->cursor = NULL;
}

static void projection_free(struct projection **slot) {
    struct projection *state = *slot;
    if (!state) return;
    projection_cursor_close(state);
    free(state->items); free(state->parts); free(state->saved); free(state);
    *slot = NULL;
}

void query_folds_cancel(struct view *v) { projection_free(&v->folds); }
void query_decorations_cancel(struct view *v) {
    projection_free(&v->decorations);
}

void query_decorations_invalidate(struct view *v) {
    struct projection *state = v->decorations;
    if (!state) return;
    projection_cursor_close(state);
    state->count = state->base = state->tree = state->status = 0;
    state->limited = state->ready = state->published = 0;
    state->budget = WORK;
    memset(state->errors, 0, sizeof state->errors);
    memset(state->present, 0, sizeof state->present);
}

void query_decorations_edit(struct view *v, const TSInputEdit *edit) {
    struct projection *state = v->decorations;
    if (!state) return;
    query_decorations_invalidate(v);
    if (!state->has_saved) return;
    state->saved_from = forest_edited_byte((uint32_t)state->saved_from, edit, 0);
    state->saved_to = forest_edited_byte((uint32_t)state->saved_to, edit, 1);
    /* Keep adjacent insertions outside the captures, inside the viewport. */
    for (uint32_t i = 0; i < state->saved_count; ++i) {
        struct capture *c = &state->saved[i];
        c->at = forest_edited_byte(c->at, edit, 1);
        c->end = forest_edited_byte(c->end, edit, 0);
    }
    qsort(state->saved, state->saved_count, sizeof *state->saved, order);
}

static rv_reply projection_cursor_start(struct projection *state, struct view *v,
                                         const rv_calls *k) {
    const struct parsed *tree = &v->forest->trees[state->tree];
    struct query *q = state->kind == FOLDS ? grammar_folds(k, tree->grammar)
                                         : grammar_decorations(k, tree->grammar);
    rv_reply result = {query_status(q, k), 0};
    if (result.status == RV_PENDING) result.status = RV_BUSY;
    if (result.status != RV_OK) {
        if (result.status != RV_BUSY) state->present[state->tree] = 1;
        return result;
    }
    if (q->missing) return (rv_reply){RV_UNSUPPORTED, 0};
    state->present[state->tree] = 1;
    state->query = q; state->base = state->count;
    state->walk_from = q->full_range || state->from < q->before
        ? 0 : (uint32_t)(state->from - q->before);
    state->walk_to = q->full_range || state->to + q->after > v->len
        ? v->len : (uint32_t)(state->to + q->after);
    state->cursor = ts_query_cursor_new();
    if (!state->cursor) return (rv_reply){RV_NOSPACE, 0};
    state->walk = ts_tree_cursor_new(ts_tree_root_node(tree->tree));
    state->options = (TSQueryCursorOptions){&state->budget, progress};
    ts_query_cursor_set_match_limit(state->cursor, MATCH_LIMIT);
    if (q->rooted) ts_query_cursor_set_max_start_depth(state->cursor, 0);
    ts_query_cursor_set_byte_range(state->cursor, state->walk_from, state->walk_to);
    ts_query_cursor_exec_with_options(state->cursor, q->data,
        ts_tree_root_node(tree->tree), &state->options);
    return result;
}

static rv_reply decoration_match(struct projection *state, struct view *v,
                                  const TSQueryMatch *match) {
    uint32_t i;
    for (i = 0; i < match->capture_count; ++i) {
        struct capture c;
        uint32_t len;
        const char *name = ts_query_capture_name_for_id(state->query->data,
            match->captures[i].index, &len);
        if (!spend(&state->budget, 1)) return (rv_reply){RV_NOSPACE, 0};
        if (*name == '_') continue;
        capture_metadata(state->query, v, match, match->captures[i], &c,
                           &state->budget);
        if (state->from == state->to || c.at >= c.end ||
            c.at >= state->to || c.end <= state->from) continue;
        if (state->count == CAPTURES || len > KIND_BYTES)
            return (rv_reply){RV_NOSPACE, 0};
        c.kind = name;
        state->items[state->count++] = c;
    }
    return (rv_reply){RV_OK, 0};
}

static rv_reply projection_step(struct projection *state, struct view *v,
                                 const rv_calls *k, uint64_t deadline) {
    while (state->tree < v->forest->count) {
        TSQueryMatch match;
        rv_reply result;
        int found;
        uint32_t before;
        if (forest_expired(deadline)) return (rv_reply){RV_BUSY, 0};
        if (state->kind == DECORATIONS &&
            !projection_tree_intersects(v, state->tree, state->from, state->to)) {
            ++state->tree; continue;
        }
        if (!state->cursor) {
            result = projection_cursor_start(state, v, k);
            if (result.status == RV_BUSY) return result;
            if (result.status == RV_NOSPACE) return result;
            if (result.status != RV_OK) {
                state->errors[state->tree++] = result.status;
                continue;
            }
        }
        found = next_match(state->query, state->cursor, &state->walk,
            state->query->rooted, &state->options, &state->budget,
            &state->limited, state->walk_from, state->walk_to, &match, deadline);
        if (!state->budget || state->limited)
            return (rv_reply){RV_NOSPACE, 0};
        if (found == -1) return (rv_reply){RV_BUSY, 0};
        if (!found) {
            projection_cursor_close(state); ++state->tree;
            continue;
        }
        if (!spend(&state->budget, 1)) return (rv_reply){RV_NOSPACE, 0};
        if (!accepted(state->query, v, &match, &state->budget)) continue;
        before = state->count;
        result = state->kind == FOLDS
            ? group_match(state->query, v, &match, state->parts,
                state->items, &state->count, 0, v->len, &state->budget)
            : decoration_match(state, v, &match);
        if (result.status == RV_NOSPACE || !state->budget)
            return (rv_reply){RV_NOSPACE, 0};
        if (result.status != RV_OK) {
            state->count = state->base;
            state->errors[state->tree++] = result.status;
            projection_cursor_close(state);
            continue;
        }
        while (before < state->count)
            state->items[before++].priority = (uint16_t)state->tree;
    }
    qsort(state->items, state->count, sizeof *state->items, order);
    state->ready = 1;
    free(state->parts); state->parts = NULL;
    return (rv_reply){RV_OK, 0};
}

static rv_reply projection_ready(struct view *v, const rv_calls *k,
                                  struct projection **slot, enum query_kind kind,
                                  uint64_t from, uint64_t to) {
    struct projection *state = *slot;
    uint64_t deadline;
    rv_reply result, paused;
    if (state && state->ready) return (rv_reply){state->status, 0};
    deadline = forest_window(v);
    if (deadline == UINT64_MAX) return (rv_reply){RV_UNSUPPORTED, 0};
    if (!deadline) return (rv_reply){RV_BUSY, 0};
    if (!state) {
        state = calloc(1, sizeof *state);
        if (!state) return (rv_reply){RV_NOSPACE, 0};
        *slot = state;
        state->kind = kind; state->from = from; state->to = to;
        state->budget = WORK;
    }
    if (!state->items) state->items = malloc(CAPTURES * sizeof *state->items);
    if (kind == FOLDS && !state->parts)
        state->parts = malloc(CAPTURES * sizeof *state->parts);
    if (!state->items || (kind == FOLDS && !state->parts)) {
        projection_free(slot); return (rv_reply){RV_NOSPACE, 0};
    }
    result = projection_step(state, v, k, deadline);
    paused = forest_pause(v);
    if (result.status != RV_OK && result.status != RV_BUSY) {
        projection_cursor_close(state);
        state->status = result.status; state->ready = 1;
    }
    return paused.status == RV_OK ? result : paused;
}

static rv_reply fold_ready(struct view *v, const rv_calls *k) {
    return projection_ready(v, k, &v->folds, FOLDS, 0, v->len);
}

static rv_reply projection_status(struct view *v, struct projection *state,
                                   uint64_t from, uint64_t to) {
    unsigned i;
    int available = 0;
    for (i = 0; i < v->forest->count; ++i) {
        if (!projection_tree_intersects(v, i, from, to)) continue;
        if (state->errors[i] && state->errors[i] != RV_UNSUPPORTED)
            return (rv_reply){state->errors[i], 0};
        if (state->present[i]) {
            if (state->errors[i]) return (rv_reply){state->errors[i], 0};
            available = 1;
        }
    }
    return (rv_reply){available ? RV_OK : RV_UNSUPPORTED, 0};
}

static rv_reply folds(struct view *v, const rv_calls *k,
                        uint64_t from, uint64_t to, rv_bytes *out) {
    struct projection *state;
    uint32_t count = 0, i;
    size_t used = 12;
    rv_reply result;
    if (from > to || to > v->len) return (rv_reply){RV_INVALID, 0};
    result = fold_ready(v, k);
    if (result.status != RV_OK) return result;
    state = v->folds;
    result = projection_status(v, state, from, to);
    if (result.status != RV_OK) return result;
    if (!view_answer(v, 12 + (size_t)state->count * 16))
        return (rv_reply){RV_NOSPACE, 0};
    for (i = 0; i < state->count; ++i) {
        struct capture c = state->items[i];
        if (from == to || c.at >= to || c.end <= from ||
            !projection_tree_intersects(v, c.priority, from, to)) continue;
        put(v->answer + used, c.at, 8);
        put(v->answer + used + 8, c.end - c.at, 8);
        used += 16; ++count;
    }
    put(v->answer, v->generation, 8); put(v->answer + 8, count, 4);
    *out = (rv_bytes){v->answer, used};
    return (rv_reply){RV_OK, 0};
}

rv_reply query_folds(struct view *v, const rv_calls *k,
                       uint64_t from, uint64_t to, rv_bytes *out) {
    uint64_t start = perf_begin(PERF_QUERY);
    rv_reply result = folds(v, k, from, to, out);
    perf_end(PERF_QUERY, start, v, result.status != RV_OK);
    return result;
}

static rv_reply decoration_answer(struct view *v, struct projection *state,
                                   uint64_t from, uint64_t to, int settled,
                                   rv_bytes *out) {
    uint32_t i, count = 0;
    size_t used = 12;
    if (!view_answer(v, 13 + (size_t)state->saved_count * (20 + KIND_BYTES)))
        return (rv_reply){RV_NOSPACE, 0};
    for (i = 0; i < state->saved_count; ++i) {
        struct capture c = state->saved[i];
        size_t len;
        if (from == to || c.at >= c.end || c.at >= to || c.end <= from) continue;
        len = strlen(c.kind);
        put(v->answer + used, c.at, 8);
        put(v->answer + used + 8, c.end - c.at, 8);
        put(v->answer + used + 16, len, 4);
        memcpy(v->answer + used + 20, c.kind, len);
        used += 20 + len; ++count;
    }
    put(v->answer, v->generation, 8); put(v->answer + 8, count, 4);
    v->answer[used++] = (uint8_t)settled;
    *out = (rv_bytes){v->answer, used};
    return (rv_reply){RV_OK, 0};
}

static rv_reply decorations(struct view *v, const rv_calls *k,
                             uint64_t from, uint64_t to, rv_bytes *out) {
    struct projection *state = v->decorations;
    rv_reply result = {RV_BUSY, 0};
    if (from > to || to > v->len) return (rv_reply){RV_INVALID, 0};
    if (state && (state->from != from || state->to != to)) {
        query_decorations_invalidate(v);
        state->from = from; state->to = to;
    }
    if (state && state->ready && state->status)
        return (rv_reply){state->status, 0};
    if (!v->unsettled) {
        result = projection_ready(v, k, &v->decorations, DECORATIONS, from, to);
        state = v->decorations;
    }
    if (result.status != RV_OK && result.status != RV_BUSY) return result;
    if (result.status == RV_BUSY) {
        if (!state || !state->has_saved || state->saved_from > from ||
            state->saved_to < to) return result;
        return decoration_answer(v, state, from, to, 0, out);
    }
    result = projection_status(v, state, from, to);
    if (result.status != RV_OK) {
        state->status = result.status;
        return result;
    }
    if (!state->published) {
        struct capture *previous = state->saved;
        state->saved = state->items; state->items = previous;
        state->saved_count = state->count;
        state->saved_from = from; state->saved_to = to;
        state->has_saved = state->published = 1;
    }
    return decoration_answer(v, state, from, to, 1, out);
}

rv_reply query_decorations(struct view *v, const rv_calls *k,
                            uint64_t from, uint64_t to, rv_bytes *out) {
    uint64_t start = perf_begin(PERF_QUERY);
    rv_reply result = decorations(v, k, from, to, out);
    perf_end(PERF_QUERY, start, v, result.status != RV_OK && result.status != RV_BUSY);
    return result;
}

static struct indent_metadata indent_metadata(struct query *q,
                                                uint16_t pattern,
                                                unsigned *budget) {
    struct indent_metadata out = {.increment = 1};
    struct predicate *p;
    for (p = q->patterns[pattern]; p; p = p->next) {
        const char *key;
        if (!spend(budget, 1)) break;
        if (p->op != SET) continue;
        key = string(q, p->args[1]);
        if (!strcmp(key, "indent.immediate")) out.flags |= IND_IMMEDIATE;
        else if (!strcmp(key, "indent.start_at_same_line"))
            out.flags |= IND_SAME_LINE;
        else if (!strcmp(key, "indent.avoid_last_matching_next"))
            out.flags |= IND_AVOID_LAST;
        else if (!strcmp(key, "indent.open_delimiter"))
            out.open = string(q, p->args[2]);
        else if (!strcmp(key, "indent.close_delimiter"))
            out.close = string(q, p->args[2]);
        else if (!strcmp(key, "indent.increment"))
            integer(q, p->args[2], &out.increment);
    }
    return out;
}

static int indent_child_before(TSNode parent, TSNode a, TSNode b,
                                  unsigned *budget) {
    uint32_t i;
    if (ts_node_is_null(b)) return 1;
    if (ts_node_start_byte(a) != ts_node_start_byte(b))
        return ts_node_start_byte(a) < ts_node_start_byte(b);
    for (i = 0; i < ts_node_child_count(parent); ++i) {
        TSNode child = ts_node_child(parent, i);
        if (!spend(budget, 1)) return 0;
        if (ts_node_eq(child, a)) return 1;
        if (ts_node_eq(child, b)) return 0;
    }
    return 0;
}

static void indent_fact(struct indent_node *out, unsigned kind,
                           uint16_t pattern, struct indent_metadata metadata) {
    unsigned flag = 1u << kind;
    if ((out->kinds & flag) && out->patterns[kind] > pattern) return;
    out->kinds |= flag; out->patterns[kind] = pattern;
    if (kind == IND_BEGIN) out->begin = metadata.flags;
    if (kind == IND_ALIGN) out->align = metadata;
}

static int indent_match(struct query *q, const TSQueryMatch *match,
                           struct indent_node *nodes, unsigned count,
                           unsigned *budget) {
    uint32_t i;
    struct indent_metadata metadata = indent_metadata(q,
        match->pattern_index, budget);
    for (i = 0; i < match->capture_count; ++i) {
        unsigned kind, j;
        uint32_t len;
        TSNode node = match->captures[i].node;
        TSNode parent = ts_node_parent(node);
        const char *name = ts_query_capture_name_for_id(q->data,
            match->captures[i].index, &len);
        if (!spend(budget, 1)) return 0;
        if (*name == '_') continue;
        for (kind = 0; kind < IND_KINDS; ++kind)
            if (!strcmp(name, indent_kinds[kind])) break;
        for (j = 0; j < count; ++j) {
            struct indent_node *out = &nodes[j];
            if (!spend(budget, 1)) return 0;
            if (ts_node_eq(out->node, node))
                indent_fact(out, kind, match->pattern_index, metadata);
            if (kind != IND_ALIGN || !ts_node_eq(out->node, parent)) continue;
            if (ts_node_eq(out->child, node) &&
                out->child_pattern > match->pattern_index) continue;
            if (!ts_node_eq(out->child, node) &&
                !indent_child_before(parent, node, out->child, budget))
                continue;
            out->child = node;
            out->child_align = metadata;
            out->child_pattern = match->pattern_index;
        }
    }
    return *budget != 0;
}

rv_reply query_indent_nodes(struct view *v, const rv_calls *k,
                              const struct parsed *tree,
                              struct indent_node *nodes, unsigned count,
                              unsigned *budget) {
    struct query *q = grammar_indents(k, tree->grammar);
    TSQueryCursor *cursor;
    TSQueryCursorOptions options = {budget, progress};
    rv_reply result = {query_status(q, k), 0};
    unsigned i;
    if (result.status == RV_PENDING) result.status = RV_BUSY;
    if (result.status != RV_OK) return result;
    if (q->missing) return (rv_reply){RV_UNSUPPORTED, 0};
    if (!ts_query_pattern_count(q->data)) return result;
    cursor = ts_query_cursor_new();
    if (!cursor) return (rv_reply){RV_NOSPACE, 0};
    ts_query_cursor_set_match_limit(cursor, MATCH_LIMIT);
    /* Rooted query starts need only the chosen ancestors and, for error
       recovery, their immediate children. Keep capture identity, not ranges. */
    for (i = 0; i < (q->rooted ? count : 1); ++i) {
        TSQueryMatch match;
        TSNode root = q->rooted ? nodes[i].node : ts_tree_root_node(tree->tree);
        TSNode parent = ts_node_parent(root);
        uint32_t depth = !ts_node_is_null(parent) && ts_node_has_error(parent);
        ts_query_cursor_set_max_start_depth(cursor,
            q->rooted ? depth : UINT32_MAX);
        ts_query_cursor_exec_with_options(cursor, q->data, root, &options);
        while (ts_query_cursor_next_match(cursor, &match)) {
            if (!spend(budget, 1)) break;
            if (!accepted(q, v, &match, budget)) continue;
            if (!indent_match(q, &match, nodes, count, budget)) break;
        }
        if (!*budget || ts_query_cursor_did_exceed_match_limit(cursor)) {
            result.status = RV_NOSPACE; break;
        }
    }
    ts_query_cursor_delete(cursor);
    return result;
}

void query_injections_free(struct injection *group) {
    while (group) {
        struct injection *next = group->next;
        free(group->ranges);
        free(group);
        group = next;
    }
}

static TSPoint moved_point(struct view *v, TSPoint point, uint32_t from,
                            uint32_t to, unsigned *budget) {
    while (from < to && spend(budget, 1)) {
        if (v->text[from++] == '\n') { ++point.row; point.column = 0; }
        else ++point.column;
    }
    while (from > to && spend(budget, 1)) {
        if (v->text[--from] == '\n') {
            uint32_t at = from;
            --point.row;
            point.column = 0;
            while (at && v->text[at - 1] != '\n' && spend(budget, 1)) {
                --at; ++point.column;
            }
        } else --point.column;
    }
    return point;
}

static TSRange capture_range(struct query *q, struct view *v,
                              const TSQueryMatch *m, TSQueryCapture cap,
                              unsigned *budget) {
    struct capture meta;
    TSRange range;
    capture_metadata(q, v, m, cap, &meta, budget);
    range.start_byte = meta.at; range.end_byte = meta.end;
    range.start_point = moved_point(v, ts_node_start_point(cap.node),
        ts_node_start_byte(cap.node), meta.at, budget);
    range.end_point = moved_point(v, ts_node_end_point(cap.node),
        ts_node_end_byte(cap.node), meta.end, budget);
    return range;
}

static int append_range(struct injection *group, TSRange range,
                         unsigned *total, unsigned *budget) {
    TSRange *grown;
    if (range.start_byte >= range.end_byte) return 1;
    if (!spend(budget, 1) || *total == FOREST_RANGES) return 0;
    grown = realloc(group->ranges, (group->count + 1) * sizeof *grown);
    if (!grown) return 0;
    group->ranges = grown;
    group->ranges[group->count++] = range;
    ++*total;
    return 1;
}

static int clipped_range(struct injection *group, TSRange range,
                          const struct parsed *parent, unsigned *total,
                          unsigned *budget) {
    uint32_t i;
    if (!parent->count) return append_range(group, range, total, budget);
    for (i = 0; i < parent->count; ++i) {
        TSRange clip = range, bound = parent->ranges[i];
        if (!spend(budget, 1)) return 0;
        if (clip.start_byte < bound.start_byte) {
            clip.start_byte = bound.start_byte;
            clip.start_point = bound.start_point;
        }
        if (clip.end_byte > bound.end_byte) {
            clip.end_byte = bound.end_byte;
            clip.end_point = bound.end_point;
        }
        if (!append_range(group, clip, total, budget)) return 0;
    }
    return 1;
}

static int content_ranges(struct query *q, struct view *v,
                           const TSQueryMatch *match, TSQueryCapture cap,
                           int children, const struct parsed *parent,
                           struct injection *group, unsigned *total,
                           unsigned *budget) {
    TSRange range = capture_range(q, v, match, cap, budget), part = range;
    TSTreeCursor cursor;
    int result = 0;
    if (children || !ts_node_named_child_count(cap.node))
        return clipped_range(group, range, parent, total, budget);
    cursor = ts_tree_cursor_new(cap.node);
    if (ts_tree_cursor_goto_first_child(&cursor)) do {
        TSNode child = ts_tree_cursor_current_node(&cursor);
        uint32_t start = ts_node_start_byte(child), end = ts_node_end_byte(child);
        if (!spend(budget, 1)) goto done;
        /* Indexed child reads rescan long Markdown continuation lists. */
        if (!ts_node_is_named(child) || start == end ||
            end <= part.start_byte || start >= range.end_byte) continue;
        if (start > part.start_byte) {
            part.end_byte = start;
            part.end_point = ts_node_start_point(child);
            if (!clipped_range(group, part, parent, total, budget)) goto done;
        }
        part.start_byte = end;
        part.start_point = ts_node_end_point(child);
    } while (ts_tree_cursor_goto_next_sibling(&cursor));
    part.end_byte = range.end_byte; part.end_point = range.end_point;
    result = clipped_range(group, part, parent, total, budget);
done:
    ts_tree_cursor_delete(&cursor);
    return result;
}

static void captured_language(struct query *q, struct view *v,
                               const TSQueryMatch *match, TSQueryCapture cap,
                               char name[65], unsigned *budget) {
    char normalized[65];
    TSRange range = capture_range(q, v, match, cap, budget);
    struct predicate *p;
    uint32_t at = range.start_byte, end = range.end_byte, i, used = 0;
    for (p = q->patterns[match->pattern_index]; p; p = p->next) {
        if (!spend(budget, 1)) break;
        if (p->op == MIME && p->args[1].value_id == cap.index && end > at + 2)
            for (i = end - 2; i > at; --i) {
                if (!spend(budget, 1)) break;
                if (v->text[i] == '/') { at = i + 1; break; }
            }
    }
    name[0] = 0;
    for (i = at; i < end; ++i) {
        unsigned char c = v->text[i];
        if (!spend(budget, 1) || used == 64) return;
        if (c == ' ' || (c >= 9 && c <= 13)) continue;
        if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
        if (c == '-') c = '_';
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'))
            return;
        normalized[used++] = (char)c;
    }
    normalized[used] = 0;
    strcpy(name, normalized);
}

static void injection_metadata(struct query *q, const TSQueryMatch *match,
                                const struct parsed *parent, char name[65],
                                int *combined, int *children) {
    struct predicate *p;
    int self = 0;
    name[0] = 0; *combined = 0; *children = 0;
    for (p = q->patterns[match->pattern_index]; p; p = p->next) {
        const char *key;
        if (p->op != SET) continue;
        key = string(q, p->args[1]);
        if (!strcmp(key, "injection.language"))
            strcpy(name, string(q, p->args[2]));
        else if (!strcmp(key, "injection.self")) self = 1;
        else if (!strcmp(key, "injection.combined")) *combined = 1;
        else if (!strcmp(key, "injection.include-children")) *children = 1;
    }
    if (self) strcpy(name, parent->grammar->name);
}

static int advance_node(TSTreeCursor *walk, uint32_t from, uint32_t to) {
    TSNode node = ts_tree_cursor_current_node(walk);
    if (ts_node_start_byte(node) <= to && ts_node_end_byte(node) >= from &&
        ts_tree_cursor_goto_first_child(walk)) return 1;
    while (!ts_tree_cursor_goto_next_sibling(walk))
        if (!ts_tree_cursor_goto_parent(walk)) return 0;
    return 1;
}

static int next_match(struct query *q, TSQueryCursor *cursor,
                                 TSTreeCursor *walk, int rooted,
                                 TSQueryCursorOptions *options,
                                 unsigned *budget, int *limited,
                                 uint32_t from, uint32_t to, TSQueryMatch *match,
                                 uint64_t deadline) {
    for (;;) {
        if (forest_expired(deadline)) return -1;
        if (ts_query_cursor_next_match(cursor, match)) return 1;
        TSNode node;
        if (ts_query_cursor_did_exceed_match_limit(cursor)) {
            *limited = 1; return 0;
        }
        if (!rooted || !advance_node(walk, from, to)) return 0;
        node = ts_tree_cursor_current_node(walk);
        if (ts_node_start_byte(node) > to) return 0;
        if (!spend(budget, 1 + ts_query_pattern_count(q->data))) return 0;
        if (ts_node_end_byte(node) < from) continue;
        ts_query_cursor_exec_with_options(cursor, q->data, node, options);
    }
}

struct injection_query {
    struct query *query;
    const struct parsed *parent;
    uint32_t from, to;
    struct injection *groups, **tail;
    unsigned total, count;
    int rooted, limited;
    TSTreeCursor walk;
    TSQueryCursor *cursor;
    TSQueryCursorOptions options;
};

void query_injections_cancel(struct injection_query *state) {
    if (!state) return;
    if (state->cursor) {
        ts_tree_cursor_delete(&state->walk);
        ts_query_cursor_delete(state->cursor);
    }
    query_injections_free(state->groups);
    free(state);
}

rv_reply query_injections_start(struct query *q,
                          const struct parsed *parent,
                          uint32_t from, uint32_t to, unsigned *budget,
                          struct injection_query **out) {
    struct injection_query *state;
    if (!q || !*budget) return (rv_reply){RV_NOSPACE, 0};
    if (!q->data) return (rv_reply){RV_UNSUPPORTED, 0};
    state = calloc(1, sizeof *state);
    if (!state) return (rv_reply){RV_NOSPACE, 0};
    state->query = q; state->parent = parent;
    state->from = from; state->to = to;
    state->rooted = q->rooted; state->tail = &state->groups;
    state->options = (TSQueryCursorOptions){budget, progress};
    if (!q->missing && ts_query_pattern_count(q->data)) {
        state->cursor = ts_query_cursor_new();
        if (!state->cursor) { free(state); return (rv_reply){RV_NOSPACE, 0}; }
        ts_query_cursor_set_match_limit(state->cursor, MATCH_LIMIT);
        state->walk = ts_tree_cursor_new(ts_tree_root_node(parent->tree));
        /* Rooted starts avoid searching long, hidden repetition ancestors. */
        if (state->rooted) ts_query_cursor_set_max_start_depth(state->cursor, 0);
        ts_query_cursor_exec_with_options(state->cursor, q->data,
            ts_tree_root_node(parent->tree), &state->options);
    }
    *out = state;
    return (rv_reply){RV_OK, 0};
}

static rv_reply injection_step(struct injection_query *state, struct view *v,
                                uint64_t deadline, struct injection **out,
                                unsigned *budget, int *done) {
    struct query *q = state->query;
    const struct parsed *parent = state->parent;
    TSQueryMatch match;
    rv_reply result = {RV_OK, 0};
    int found = 0;
    *done = 0;
    while (state->cursor && (found = next_match(q, state->cursor,
            &state->walk, state->rooted, &state->options, budget,
            &state->limited, state->from, state->to, &match, deadline)) == 1) {
        char name[65];
        int combined, children;
        uint32_t i;
        struct injection *group = NULL;
        if (!spend(budget, 1)) break;
        if (!accepted(q, v, &match, budget)) continue;
        injection_metadata(q, &match, parent, name, &combined, &children);
        for (i = 0; i < match.capture_count; ++i) {
            uint32_t len;
            const char *kind = ts_query_capture_name_for_id(q->data,
                match.captures[i].index, &len);
            if (!spend(budget, 1)) break;
            if (!strcmp(kind, "injection.language"))
                captured_language(q, v, &match, match.captures[i], name, budget);
        }
        if (state->count++ == FOREST_RANGES) { result.status = RV_NOSPACE; break; }
        group = calloc(1, sizeof *group);
        if (!group) { result.status = RV_NOSPACE; break; }
        strcpy(group->language, name);
        group->combined = combined; group->pattern = match.pattern_index;
        TSNode origin = state->rooted ? ts_tree_cursor_current_node(&state->walk)
                               : ts_tree_root_node(parent->tree);
        group->from = ts_node_start_byte(origin);
        group->to = ts_node_end_byte(origin);
        for (struct predicate *p = q->patterns[match.pattern_index]; p; p = p->next)
            if (p->op == OFFSET) { group->from = 0; group->to = v->len; }
        *state->tail = group; state->tail = &group->next;
        for (i = 0; i < match.capture_count; ++i) {
            uint32_t len;
            const char *kind = ts_query_capture_name_for_id(q->data,
                match.captures[i].index, &len);
            if (!spend(budget, 1)) break;
            if (!strcmp(kind, "injection.content") &&
                !content_ranges(q, v, &match, match.captures[i], children,
                                parent, group, &state->total, budget)) {
                result.status = RV_NOSPACE; break;
            }
        }
        for (i = 0; i < group->count; ++i) {
            if (group->ranges[i].start_byte < group->from)
                group->from = group->ranges[i].start_byte;
            if (group->ranges[i].end_byte > group->to)
                group->to = group->ranges[i].end_byte;
        }
        if (result.status != RV_OK) break;
    }
    if (!*budget || state->limited || (state->cursor &&
        ts_query_cursor_did_exceed_match_limit(state->cursor)))
        result.status = RV_NOSPACE;
    if (result.status != RV_OK || found != -1) {
        *done = 1;
        if (result.status == RV_OK) {
            *out = state->groups;
            state->groups = NULL;
        }
    }
    return result;
}

rv_reply query_injections_step(struct injection_query *state, struct view *v,
                                uint64_t deadline, struct injection **out,
                                unsigned *budget, int *done) {
    uint64_t start = perf_begin(PERF_QUERY);
    rv_reply result = injection_step(state, v, deadline, out, budget, done);
    perf_end(PERF_QUERY, start, v, result.status != RV_OK);
    return result;
}
