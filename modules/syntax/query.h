#ifndef SYNTAX_QUERY_H
#define SYNTAX_QUERY_H

/* Private shared query lifetime; views borrow until module stop. */
struct query;
struct query *query_load(const rv_calls *, const char *, const char *,
                         const TSLanguage *);
struct query *query_injection_load(const rv_calls *, const char *,
                                   const char *, const TSLanguage *);
void query_stop(void);
struct parsed;
struct injection;
rv_reply query_injections(struct query *, struct view *, const struct parsed *,
                          uint32_t, uint32_t, struct injection **, unsigned *);
void query_injections_free(struct injection *);
rv_reply query_tokens(struct view *, uint64_t, uint64_t,
                       rv_bytes *);
void syntax_query_warning(const rv_calls *, const char *, const char *,
                           const char *);

#endif
