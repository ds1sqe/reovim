#ifndef SYNTAX_QUERY_H
#define SYNTAX_QUERY_H

/* Private shared query lifetime; views borrow until module stop. */
struct query;
struct query *query_load(const rv_calls *, const char *, const char *,
                         const TSLanguage *);
struct query *query_injection_load(const rv_calls *, const char *,
                                   const char *, const TSLanguage *);
struct query *query_object_load(const rv_calls *, const char *, const char *,
                                const TSLanguage *);
struct query *query_fold_load(const rv_calls *, const char *, const char *,
                              const TSLanguage *);
struct query *query_indent_load(const rv_calls *, const char *, const char *,
                                const TSLanguage *);
struct query *query_decoration_load(const rv_calls *, const char *, const char *,
                                    const TSLanguage *);
void query_stop(void);
void query_warnings(const rv_calls *);
int query_status(struct query *, const rv_calls *);
struct parsed;
struct injection;
struct injection_query;
rv_reply query_injections_start(struct query *, const struct parsed *,
                                 uint32_t, uint32_t, unsigned *,
                                 struct injection_query **);
rv_reply query_injections_step(struct injection_query *, struct view *,
                                uint64_t, struct injection **, unsigned *, int *);
void query_injections_cancel(struct injection_query *);
void query_injections_free(struct injection *);
rv_reply query_tokens(struct view *, const rv_calls *, uint64_t, uint64_t,
                       rv_bytes *);
rv_reply query_objects(struct view *, const rv_calls *, uint64_t, uint64_t,
                         rv_bytes *);
rv_reply query_folds(struct view *, const rv_calls *, uint64_t, uint64_t,
                       rv_bytes *);
void query_folds_cancel(struct view *);
rv_reply query_decorations(struct view *, const rv_calls *, uint64_t, uint64_t,
                            rv_bytes *);
void query_decorations_cancel(struct view *);
void query_decorations_invalidate(struct view *);
void query_decorations_edit(struct view *, const TSInputEdit *);
struct indent_node;
rv_reply query_indent_nodes(struct view *, const rv_calls *,
                              const struct parsed *, struct indent_node *,
                              unsigned, unsigned *);
void syntax_query_warning(const rv_calls *, const char *, const char *,
                           const char *);

#endif
