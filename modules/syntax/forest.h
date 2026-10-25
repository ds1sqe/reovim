#ifndef SYNTAX_FOREST_H
#define SYNTAX_FOREST_H

/* One atomic parse snapshot. Child ranges use original source coordinates. */
struct view;
enum { FOREST_DEPTH = 16, FOREST_TREES = 256, FOREST_RANGES = 4096,
       QUERY_WORK = 1000000 };
struct parsed {
    const struct grammar *grammar;
    TSTree *tree;
    struct injection *injections;
    TSRange *ranges;
    uint32_t count;
    unsigned depth, parent;
    unsigned char touched;
};
struct forest {
    struct parsed trees[FOREST_TREES + 1];
    unsigned count, ranges, records, cached_ranges;
};
struct injection {
    char language[65];
    uint16_t pattern;
    uint32_t from, to;
    int dirty;
    int combined;
    TSRange *ranges;
    uint32_t count;
    struct injection *next;
};
struct forest_job;
rv_reply forest_shift(const struct forest *, const TSInputEdit *, struct forest **);
rv_reply forest_continue(struct view *, const rv_calls *);
void forest_cancel(struct forest_job *);
void forest_note_edit(struct forest_job *, const TSInputEdit *);
uint32_t forest_edited_byte(uint32_t, const TSInputEdit *, int);
int forest_expired(uint64_t);
uint64_t forest_window(struct view *);
rv_reply forest_pause(struct view *);
void forest_free(struct forest *);
const struct parsed *forest_at(const struct view *, uint32_t);

#endif
