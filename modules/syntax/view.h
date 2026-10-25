#ifndef SYNTAX_VIEW_H
#define SYNTAX_VIEW_H

struct grammar;
struct forest;

struct view {
    rv_rd rd;
    size_t handles;
    rv_rd source_rd;
    rv_handle source;
    const struct grammar *language;
    uint8_t *text, *baseline;
    uint32_t len, baseline_len;
    uint64_t generation;
    uint64_t parse_after;
    int stale, dirty, fresh, gone;
    struct forest *forest;
    struct forest_job *pending;
    struct projection *folds, *decorations;
    uint32_t changed_from, changed_to;
    int unsettled;
    uint32_t parse_error;
    uint8_t *answer;
    size_t answer_capacity;
    struct view *next;
};

rv_reply view_new(const rv_calls *, rv_rd, const struct grammar *,
                  struct view *, struct view **);
void view_free(struct view *);
int view_answer(struct view *, size_t);
void view_reset_cursor(void);
rv_reply source_close(const rv_calls *, rv_handle);
rv_reply view_watch(struct view *, const rv_calls *);
rv_reply view_apply(struct view *, struct view *, const rv_calls *, uint16_t,
                    rv_bytes, rv_bytes *);

#endif
