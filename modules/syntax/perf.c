/* Bounded counters; rendering and snapshots happen only on reads. */
#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "reovim.h"
#include "tree_sitter/api.h"
#include "view.h"
#include "perf.h"

enum { STAGES = 5, HANDLES = 16, SNAPSHOT = 4096 };
static const char *names[] = {
    "fresh_parse", "incremental_parse", "query", "slice", "forest_job"
};
struct timing {
    uint64_t attempts, failures, timed, total, last, max, view, generation;
};
struct snapshot { int open; size_t len; char bytes[SNAPSHOT]; };
static struct timing timings[STAGES];
static struct snapshot snapshots[HANDLES];
static atomic_uint_fast64_t clock_failures;
static uint64_t token_generation;
static pthread_mutex_t timing_lock = PTHREAD_MUTEX_INITIALIZER;
static unsigned token_settled;
static unsigned enabled;
static unsigned frame_trace;
static _Thread_local uint64_t slice_cpu_start, job_cpu_start;
static uint64_t slice_cpu_total, job_cpu_total;

static uint64_t add(uint64_t a, uint64_t b) {
    return b > UINT64_MAX - a ? UINT64_MAX : a + b;
}

void perf_reset(void) {
    const char *mode = getenv("REOVIM_PERF_PROBES");
    pthread_mutex_lock(&timing_lock);
    memset(timings, 0, sizeof timings);
    memset(snapshots, 0, sizeof snapshots);
    atomic_store_explicit(&clock_failures, 0, memory_order_relaxed);
    token_generation = 0; token_settled = 0;
    enabled = !mode ? 0 : strcmp(mode, "all") == 0 ? 31
        : strcmp(mode, "parse") == 0 ? 27
        : strcmp(mode, "query") == 0 ? 4 : 0;
    mode = getenv("REOVIM_PERF_FRAME_TRACE");
    frame_trace = mode && strcmp(mode, "1") == 0;
    slice_cpu_start = slice_cpu_total = job_cpu_start = job_cpu_total = 0;
    pthread_mutex_unlock(&timing_lock);
}

void perf_token(const struct view *v, int settled) {
    if (!(enabled & (1u << PERF_QUERY))) return;
    pthread_mutex_lock(&timing_lock);
    token_generation = v->generation;
    token_settled = settled != 0;
    pthread_mutex_unlock(&timing_lock);
}

static uint64_t clock_ns(clockid_t clock) {
    struct timespec time;
    if (clock_gettime(clock, &time) != 0) {
        atomic_fetch_add_explicit(&clock_failures, 1, memory_order_relaxed);
        return 0;
    }
    return (uint64_t)time.tv_sec * 1000000000 + (uint64_t)time.tv_nsec;
}

uint64_t perf_begin(enum perf_stage stage) {
    if (frame_trace && stage == PERF_SLICE)
        slice_cpu_start = clock_ns(CLOCK_THREAD_CPUTIME_ID);
    if (frame_trace && stage == PERF_FOREST)
        job_cpu_start = clock_ns(CLOCK_THREAD_CPUTIME_ID);
    return enabled & (1u << stage) ? clock_ns(CLOCK_MONOTONIC) : 0;
}

void perf_end(enum perf_stage stage, uint64_t start, const struct view *v,
              int failed) {
    struct timing *t = &timings[stage];
    uint64_t end;
    if (!(enabled & (1u << stage))) return;
    end = start ? clock_ns(CLOCK_MONOTONIC) : 0;
    uint64_t cpu = frame_trace && (stage == PERF_SLICE || stage == PERF_FOREST)
        ? clock_ns(CLOCK_THREAD_CPUTIME_ID) : 0;
    pthread_mutex_lock(&timing_lock);
    if (frame_trace && stage == PERF_SLICE) {
        if (slice_cpu_start && cpu >= slice_cpu_start)
            slice_cpu_total = add(slice_cpu_total, cpu - slice_cpu_start);
        else if (slice_cpu_start && cpu)
            atomic_fetch_add_explicit(&clock_failures, 1, memory_order_relaxed);
    }
    if (frame_trace && stage == PERF_FOREST && job_cpu_start &&
        cpu >= job_cpu_start)
        job_cpu_total = add(job_cpu_total, cpu - job_cpu_start);
    t->attempts = add(t->attempts, 1);
    t->failures = add(t->failures, failed != 0);
    t->view = v->rd;
    t->generation = v->generation;
    t->last = 0;
    if (start && end >= start) {
        t->last = end - start;
        t->timed = add(t->timed, 1);
        t->total = add(t->total, t->last);
        if (t->last > t->max) t->max = t->last;
    }
    pthread_mutex_unlock(&timing_lock);
}

rv_reply perf_register(const rv_calls *k, rv_rd home) {
    rv_reply rd = k->register_(k->ctx, 2, home, "perf");
    return rd.status == RV_OK ? k->report(k->ctx, rd.value, RV_READ, NULL, 0)
                              : rd;
}

rv_reply perf_open(void *ctx, const rv_calls *k, rv_rd rd,
                       uint32_t rights) {
    size_t i;
    (void)ctx; (void)k; (void)rd; (void)rights;
    for (i = 0; i < HANDLES; ++i) {
        if (snapshots[i].open) continue;
        snapshots[i].open = 1;
        snapshots[i].len = 0;
        return (rv_reply){RV_OK, i + 1};
    }
    return (rv_reply){RV_NOSPACE, 0};
}

static rv_reply render(struct snapshot *s) {
    size_t used = 0, i;
    int n = snprintf(s->bytes, sizeof s->bytes,
                     "clock_failures %" PRIu64 "\nenabled %u\n"
                     "token.generation %" PRIu64 "\ntoken.settled %u\n"
                     "slice.trace_enabled %u\nslice.cpu_total_ns %" PRIu64
                     "\nforest_job.cpu_total_ns %" PRIu64 "\n",
                     (uint64_t)atomic_load_explicit(&clock_failures,
                                                   memory_order_relaxed),
                     enabled, token_generation,
                     token_settled, frame_trace, slice_cpu_total, job_cpu_total);
    if (n < 0 || (size_t)n >= sizeof s->bytes)
        return (rv_reply){RV_NOSPACE, 0};
    used = (size_t)n;
    for (i = 0; i < STAGES; ++i) {
        const struct timing *t = &timings[i];
        const char *fields[] = {"attempts", "failures", "timed", "total_ns",
                               "last_ns", "max_ns", "view", "generation"};
        uint64_t values[] = {t->attempts, t->failures, t->timed, t->total,
                            t->last, t->max, t->view, t->generation};
        size_t j;
        for (j = 0; j < sizeof values / sizeof *values; ++j) {
            n = snprintf(s->bytes + used, sizeof s->bytes - used,
                         "%s.%s %" PRIu64 "\n", names[i], fields[j], values[j]);
            if (n < 0 || (size_t)n >= sizeof s->bytes - used)
                return (rv_reply){RV_NOSPACE, 0};
            used += (size_t)n;
        }
    }
    s->len = used;
    return (rv_reply){RV_OK, 0};
}

rv_reply perf_read(void *ctx, const rv_calls *k, uint64_t h, uint64_t at,
                       uint8_t *buf, size_t len) {
    struct snapshot *s;
    rv_reply result;
    (void)ctx; (void)k;
    if (!h || h > HANDLES || !snapshots[h - 1].open)
        return (rv_reply){RV_INVALID, 0};
    s = &snapshots[h - 1];
    if (at == 0) {
        pthread_mutex_lock(&timing_lock);
        result = render(s);
        pthread_mutex_unlock(&timing_lock);
        if (result.status != RV_OK) return result;
    }
    if (at >= s->len) return (rv_reply){RV_OK, 0};
    if (len > s->len - (size_t)at) len = s->len - (size_t)at;
    memcpy(buf, s->bytes + at, len);
    return (rv_reply){RV_OK, len};
}

rv_reply perf_close(void *ctx, const rv_calls *k, uint64_t h) {
    (void)ctx; (void)k;
    if (!h || h > HANDLES || !snapshots[h - 1].open)
        return (rv_reply){RV_INVALID, 0};
    snapshots[h - 1].open = 0;
    return (rv_reply){RV_OK, 0};
}
