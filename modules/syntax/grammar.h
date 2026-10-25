#ifndef SYNTAX_GRAMMAR_H
#define SYNTAX_GRAMMAR_H

/* Module-owned grammar and query lifetime, borrowed by view forests. */
struct query;
struct grammar {
    char name[65];
    const TSLanguage *data;
    struct query *highlights, *injections;
};
rv_reply grammar_load(const rv_calls *, const char *, int,
                      const struct grammar **);

struct query *grammar_objects(const rv_calls *, const struct grammar *);
struct query *grammar_folds(const rv_calls *, const struct grammar *);
struct query *grammar_indents(const rv_calls *, const struct grammar *);
struct query *grammar_decorations(const rv_calls *, const struct grammar *);

#endif
