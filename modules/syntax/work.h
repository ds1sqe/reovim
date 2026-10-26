#ifndef SYNTAX_WORK_H
#define SYNTAX_WORK_H
#include "reovim-work.h"

/* Private hosted work door; e.g. work_start(&owned) transfers only on OK.
 * See the trusted ABI header for ownership, polling and cancellation. */
int work_available(void);
rv_reply work_start(const rv_owned_work *);
rv_reply work_poll(uint64_t, rv_owned_work *);
void work_release(uint64_t);
void work_stop(void);
#endif
