#ifndef SYNTAX_QUERY_H
#define SYNTAX_QUERY_H

/* Private shared query lifetime; views borrow until module stop. */
struct query;
struct query *query_load(const rv_calls *, const char *, const char *,
                         const TSLanguage *);
void query_stop(void);
rv_reply query_tokens(struct query *, struct view *, uint64_t, uint64_t,
                       rv_bytes *);
void syntax_query_warning(const rv_calls *, const char *, const char *);

#endif
