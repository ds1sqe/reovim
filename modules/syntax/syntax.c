/* Hosted syntax payload and on-demand language libraries. */
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "apis.h"
#include "perf.h"
#include "grammar.h"
#include "forest.h"
#include "query.h"
#include "work.h"

enum { LANGUAGE_BYTES = 64 };

struct language {
    struct grammar grammar;
    void *library;
    struct language *next;
};

static struct language *languages;
static char missing[FOREST_TREES][65];
static unsigned missing_count;
static unsigned char missing_reported[FOREST_TREES];
static pthread_mutex_t grammar_lock = PTHREAD_MUTEX_INITIALIZER;

static char parser_dir[4096];

static void put64(uint8_t *out, uint64_t value) {
    size_t i;
    for (i = 0; i < 8; ++i)
        out[i] = (uint8_t)(value >> (8 * i));
}

static uint64_t lookup(const rv_calls *k, uint64_t parent, const char *name) {
    uint8_t request[32] = {0};
    rv_bytes reply;
    rv_reply result;
    uint64_t rd = 0;
    size_t i, len = strlen(name);
    /* Sequence 0, Request, Lookup; these internal names fit one length byte. */
    request[8] = 1;
    put64(request + 10, parent);
    request[18] = (uint8_t)len;
    memcpy(request + 22, name, len);
    result = k->submit(k->ctx, (rv_bytes){request, 22 + len}, &reply);
    if (result.status != RV_OK || reply.len != 19 ||
        reply.ptr[8] != 2 || reply.ptr[9] != 0 || reply.ptr[10] != 1)
        return 0;
    for (i = 0; i < 8; ++i)
        rd |= (uint64_t)reply.ptr[11 + i] << (8 * i);
    return rd;
}

static void log_warning(const rv_calls *k, const char *text) {
    if (!k) return;
    uint8_t request[8192 + 30] = {0};
    rv_bytes reply;
    rv_reply opened;
    uint64_t sys = lookup(k, 0, "sys");
    uint64_t log = sys ? lookup(k, sys, "log") : 0;
    size_t i, len;
    if (!log)
        return;
    len = strlen(text);
    if (len > sizeof request - 30)
        return;
    opened = k->open(k->ctx, log, RV_WRITE);
    if (opened.status != RV_OK)
        return;
    request[8] = 1;
    request[9] = 3;
    put64(request + 10, opened.value);
    for (i = 0; i < 4; ++i)
        request[26 + i] = (uint8_t)(len >> (8 * i));
    memcpy(request + 30, text, len);
    k->submit(k->ctx, (rv_bytes){request, 30 + len}, &reply);
    request[9] = 6;
    k->submit(k->ctx, (rv_bytes){request, 18}, &reply);
}

static rv_reply missing_parser(const rv_calls *k, const char *name,
                               const char *path, int injected) {
    char text[8192];
    if (injected) {
        snprintf(text, sizeof text,
            "<4>syntax: no usable injected parser for %s at %s", name, path);
    } else {
        snprintf(text, sizeof text,
            "<4>syntax.open: no usable parser for %s at %s; "
            "run scripts/syntax-install.sh %s", name, path, name);
    }
    log_warning(k, text);
    return (rv_reply){injected ? RV_INVALID : RV_UNSUPPORTED, 0};
}

void syntax_query_warning(const rv_calls *k, const char *name,
                          const char *kind, const char *reason) {
    char text[8192];
    snprintf(text, sizeof text,
        "<4>syntax: %s for %s refused: %s", kind, name, reason);
    log_warning(k, text);
}

static rv_reply directory(void) {
    const char *configured = getenv("REOVIM_SYNTAX_PARSER_DIR");
    const char *data = getenv("XDG_DATA_HOME");
    const char *home = getenv("HOME");
    int len;
    if (configured && *configured)
        len = snprintf(parser_dir, sizeof parser_dir, "%s", configured);
    else if (data && *data)
        len = snprintf(parser_dir, sizeof parser_dir,
                       "%s/reovim/site/parser", data);
    else if (home && *home)
        len = snprintf(parser_dir, sizeof parser_dir,
                       "%s/.local/share/reovim/site/parser", home);
    else
        return (rv_reply){RV_INVALID, 0};
    return (rv_reply){len < 0 || (size_t)len >= sizeof parser_dir
                     ? RV_NOSPACE : RV_OK, 0};
}

#include "view.h"
#include "query.h"

static struct view *views;
static rv_rd home_rd;
static uint8_t answer[8];

static rv_reply start(void *ctx, const rv_calls *k, rv_rd home) {
    const rv_bytes api = {syntax_decl, sizeof syntax_decl};
    rv_reply rd;
    (void)ctx;
    if (!work_available()) return (rv_reply){RV_UNSUPPORTED, 0};
    view_reset_cursor();
    perf_reset();
    rd = directory();
    if (rd.status != RV_OK)
        return rd;
    home_rd = home;
    rd = k->register_(k->ctx, 0, home, "open");
    if (rd.status != RV_OK)
        return rd;
    rd = k->report(k->ctx, rd.value, RV_WRITE, &api, 1);
    return rd.status == RV_OK ? perf_register(k, home) : rd;
}

static void stop(void *ctx) {
    (void)ctx;
    view_reset_cursor();
    perf_reset();
    while (views) {
        struct view *next = views->next;
        view_free(views);
        views = next;
    }
    query_stop();
    missing_count = 0;
    while (languages) {
        struct language *next = languages->next;
        dlclose(languages->library);
        free(languages);
        languages = next;
    }
    work_stop();
}

static rv_reply open_(void *ctx, const rv_calls *k, rv_rd rd,
                      uint32_t rights) {
    (void)ctx; (void)k; (void)rights;
    return (rv_reply){RV_OK, rd};
}

static struct language *known_language(const char *name) {
    struct language *loaded;
    for (loaded = languages; loaded; loaded = loaded->next)
        if (!strcmp(loaded->grammar.name, name)) return loaded;
    return NULL;
}

static struct language *cached_language(const char *name) {
    struct language *loaded;
    pthread_mutex_lock(&grammar_lock);
    loaded = known_language(name);
    pthread_mutex_unlock(&grammar_lock);
    return loaded;
}

static const struct grammar *installed(struct language *loaded) {
    struct language *before;
    pthread_mutex_lock(&grammar_lock);
    before = known_language(loaded->grammar.name);
    if (!before) { loaded->next = languages; languages = loaded; }
    for (size_t i = 0; i < missing_count; ++i) {
        if (strcmp(missing[i], loaded->grammar.name)) continue;
        --missing_count;
        memcpy(missing[i], missing[missing_count], sizeof missing[i]);
        missing_reported[i] = missing_reported[missing_count];
        break;
    }
    pthread_mutex_unlock(&grammar_lock);
    if (!before) return &loaded->grammar;
    dlclose(loaded->library);
    free(loaded);
    return &before->grammar;
}

static void grammar_warnings(const rv_calls *k) {
    char name[65] = "", path[sizeof parser_dir + LANGUAGE_BYTES + 5];
    pthread_mutex_lock(&grammar_lock);
    for (size_t i = 0; i < missing_count; ++i) {
        if (missing_reported[i]) continue;
        strcpy(name, missing[i]); missing_reported[i] = 1;
        break;
    }
    pthread_mutex_unlock(&grammar_lock);
    if (!*name) return;
    snprintf(path, sizeof path, "%s/%s.so", parser_dir, name);
    missing_parser(k, name, path, 1);
}

static rv_reply load_language(const rv_calls *k, const char *name,
                              int injected, const struct grammar **result) {
    struct language *loaded;
    const TSLanguage *(*entry)(void);
    const TSLanguage *data;
    TSParser *parser;
    char path[sizeof parser_dir + LANGUAGE_BYTES + 5], symbol[96];
    void *library;
    loaded = cached_language(name);
    if (loaded) { *result = &loaded->grammar; return (rv_reply){RV_OK, 0}; }
    snprintf(path, sizeof path, "%s/%s.so", parser_dir, name);
    snprintf(symbol, sizeof symbol, "tree_sitter_%s", name);
    library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!library) {
        return missing_parser(k, name, path, injected);
    }
    entry = (const TSLanguage *(*)(void))dlsym(library, symbol);
    parser = ts_parser_new();
    if (!parser) {
        dlclose(library);
        return (rv_reply){RV_NOSPACE, 0};
    }
    data = entry ? entry() : NULL;
    if (!data || !ts_parser_set_language(parser, data)) {
        ts_parser_delete(parser);
        dlclose(library);
        return missing_parser(k, name, path, injected);
    }
    ts_parser_delete(parser);
    loaded = malloc(sizeof *loaded);
    if (!loaded) {
        dlclose(library);
        return (rv_reply){RV_NOSPACE, 0};
    }
    strcpy(loaded->grammar.name, name);
    loaded->library = library;
    loaded->grammar.data = data;
    loaded->grammar.highlights = query_load(k, parser_dir, name, data);
    loaded->grammar.injections = query_injection_load(k, parser_dir, name, data);
    *result = installed(loaded);
    return (rv_reply){RV_OK, 0};
}

struct query *grammar_objects(const rv_calls *k,
                               const struct grammar *grammar) {
    return query_object_load(k, parser_dir, grammar->name, grammar->data);
}

struct query *grammar_folds(const rv_calls *k,
                             const struct grammar *grammar) {
    return query_fold_load(k, parser_dir, grammar->name, grammar->data);
}

struct query *grammar_indents(const rv_calls *k,
                               const struct grammar *grammar) {
    return query_indent_load(k, parser_dir, grammar->name, grammar->data);
}

struct query *grammar_decorations(const rv_calls *k,
                                  const struct grammar *grammar) {
    return query_decoration_load(k, parser_dir, grammar->name, grammar->data);
}

rv_reply grammar_load(const rv_calls *k, const char *name, int optional,
                       const struct grammar **out) {
    size_t i, len = strlen(name);
    rv_reply result;
    if (!len || len > LANGUAGE_BYTES || name[0] < 'a' || name[0] > 'z')
        return (rv_reply){RV_INVALID, 0};
    for (i = 1; i < len; ++i)
        if (!((name[i] >= 'a' && name[i] <= 'z') ||
              (name[i] >= '0' && name[i] <= '9') || name[i] == '_'))
            return (rv_reply){RV_INVALID, 0};
    if (optional) {
        struct language *known = cached_language(name);
        if (known) { *out = &known->grammar; return (rv_reply){RV_OK, 0}; }
        pthread_mutex_lock(&grammar_lock);
        for (i = 0; i < missing_count; ++i)
            if (!strcmp(missing[i], name)) break;
        int absent = i != missing_count;
        int full = missing_count == FOREST_TREES;
        pthread_mutex_unlock(&grammar_lock);
        if (absent) return (rv_reply){RV_INVALID, 0};
        if (full) return (rv_reply){RV_NOSPACE, 0};
    }
    result = load_language(k, name, optional, out);
    if (optional && result.status == RV_INVALID) {
        pthread_mutex_lock(&grammar_lock);
        for (i = 0; i < missing_count; ++i)
            if (!strcmp(missing[i], name)) break;
        if (i == missing_count && missing_count < FOREST_TREES) {
            strcpy(missing[i], name); missing_reported[i] = k != NULL;
            ++missing_count;
        }
        pthread_mutex_unlock(&grammar_lock);
    }
    return result;
}

static rv_reply language(const rv_calls *k, rv_bytes in,
                         const struct grammar **result) {
    uint32_t len = 0;
    char name[LANGUAGE_BYTES + 1];
    size_t i;
    if (in.len < 12)
        return (rv_reply){RV_INVALID, 0};
    for (i = 0; i < 4; ++i)
        len |= (uint32_t)in.ptr[8 + i] << (8 * i);
    if (len == 0 || len > LANGUAGE_BYTES || in.len - 12 != len)
        return (rv_reply){RV_INVALID, 0};
    if (in.ptr[12] < 'a' || in.ptr[12] > 'z')
        return (rv_reply){RV_INVALID, 0};
    for (i = 1; i < len; ++i) {
        uint8_t c = in.ptr[12 + i];
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'))
            return (rv_reply){RV_INVALID, 0};
    }
    memcpy(name, in.ptr + 12, len);
    name[len] = 0;
    return load_language(k, name, 0, result);
}

static rv_reply call(void *ctx, const rv_calls *k, uint64_t h, rv_hash api,
                     uint16_t method, rv_bytes in, rv_bytes *out) {
    const rv_bytes declaration = {view_decl, sizeof view_decl};
    struct view *view;
    rv_reply rd, reported;
    const struct grammar *data;
    uint64_t source = 0;
    size_t i;
    (void)ctx; (void)h;
    if (api != syntax_hash || method != 0)
        return (rv_reply){RV_UNSUPPORTED, 0};
    reported = language(k, in, &data);
    if (reported.status != RV_OK)
        return reported;
    for (i = 0; i < 8; ++i)
        source |= (uint64_t)in.ptr[i] << (8 * i);
    reported = view_new(k, source, data, views, &view);
    if (reported.status != RV_OK)
        return reported;
    rd = k->register_(k->ctx, 1, home_rd, NULL);
    if (rd.status != RV_OK) {
        view_free(view);
        return rd;
    }
    reported = k->report(k->ctx, rd.value, RV_READ | RV_WRITE,
                         &declaration, 1);
    if (reported.status != RV_OK) {
        k->unregister(k->ctx, rd.value);
        view_free(view);
        return reported;
    }
    view->rd = rd.value;
    view->next = views;
    views = view;
    for (i = 0; i < sizeof answer; ++i)
        answer[i] = (uint8_t)(rd.value >> (8 * i));
    *out = (rv_bytes){answer, sizeof answer};
    return (rv_reply){RV_OK, 0};
}

static rv_reply view_open(void *ctx, const rv_calls *k, rv_rd rd,
                          uint32_t rights) {
    struct view *view;
    (void)ctx; (void)rights;
    for (view = views; view; view = view->next) {
        if (view->rd == rd) {
            if (view->handles == SIZE_MAX)
                return (rv_reply){RV_NOSPACE, 0};
            if (!view->handles) {
                rv_reply opened = k->open(k->ctx, view->source_rd, RV_READ);
                if (opened.status != RV_OK)
                    return opened;
                view->source = opened.value;
                opened = view_watch(view, k);
                if (opened.status != RV_OK) {
                    source_close(k, view->source);
                    view->source = 0;
                    return opened;
                }
            }
            ++view->handles;
            return (rv_reply){RV_OK, rd};
        }
    }
    return (rv_reply){RV_GONE, 0};
}

static rv_reply view_close(void *ctx, const rv_calls *k, uint64_t h) {
    struct view **link = &views;
    (void)ctx;
    while (*link) {
        struct view *view = *link;
        if (view->rd == h) {
            if (--view->handles == 0) {
                rv_reply reply = k->unregister(k->ctx, view->rd);
                *link = view->next;
                source_close(k, view->source);
                view_free(view);
                return reply;
            }
            return (rv_reply){RV_OK, 0};
        }
        link = &view->next;
    }
    return (rv_reply){RV_GONE, 0};
}

static rv_reply view_call(void *ctx, const rv_calls *k, uint64_t h,
                          rv_hash api, uint16_t method, rv_bytes in,
                          rv_bytes *out) {
    struct view *view;
    (void)ctx;
    if (api != view_hash || method > 7)
        return (rv_reply){RV_UNSUPPORTED, 0};
    for (view = views; view; view = view->next) {
        if (view->rd == h) {
            grammar_warnings(k);
            query_warnings(k);
            return view_apply(view, views, k, method, in, out);
        }
    }
    return (rv_reply){RV_GONE, 0};
}

static const rv_driver drivers[] = {
    {NULL, NULL, open_, NULL, NULL, call, NULL, NULL},
    {NULL, NULL, view_open, NULL, NULL, view_call, NULL, view_close},
    {NULL, NULL, perf_open, perf_read, NULL, NULL, NULL, perf_close},
};
static const rv_module module = {
    RV_MAGIC, RV_ABI, "syntax", NULL, start, stop, drivers, 3
};

/* Load with the native ABI, for example `load target/syntax.rvm`. */
const rv_module *rv_module_entry(void) { return &module; }
