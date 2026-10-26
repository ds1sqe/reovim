#ifndef SYNTAX_PERF_H
#define SYNTAX_PERF_H

/* Hosted, module-private observations; zero start means timing disabled. */
enum perf_stage {
    PERF_FRESH, PERF_INCREMENTAL, PERF_QUERY, PERF_SLICE, PERF_FOREST
};
struct view;
void perf_reset(void);
void perf_token(const struct view *, int settled);
uint64_t perf_begin(enum perf_stage);
void perf_end(enum perf_stage, uint64_t, const struct view *, int);
rv_reply perf_register(const rv_calls *, rv_rd);
rv_reply perf_open(void *, const rv_calls *, rv_rd, uint32_t);
rv_reply perf_read(void *, const rv_calls *, uint64_t, uint64_t,
                   uint8_t *, size_t);
rv_reply perf_close(void *, const rv_calls *, uint64_t);

#endif
