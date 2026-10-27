/* Process exit must not finalize a Module behind its host's live work. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include "reovim-work.h"
#include "tree_sitter/api.h"
#include "../view.h"
#include "../query.h"

static rv_owned_work held;

static rv_reply start(void *ctx, const rv_owned_work *work) {
    (void)ctx;
    assert(!held.run);
    assert(work->data && work->run && work->drop);
    held = *work;
    return (rv_reply){RV_OK, 1};
}

static rv_reply poll(void *ctx, uint64_t id, rv_owned_work *out) {
    (void)ctx; (void)id;
    *out = (rv_owned_work){0};
    return (rv_reply){RV_PENDING, 1};
}

static rv_reply discard(void *ctx, uint64_t id) {
    (void)ctx; (void)id;
    fputs("process exit discarded a live native job\n", stderr);
    _Exit(1);
}

int main(void) {
    rv_jobs jobs = {RV_JOBS_ABI, &held, start, poll, discard, discard};
    assert(rv_module_bind_jobs(&jobs).status == RV_OK);
    struct query *query = query_load(NULL, "unused", "rust", NULL);
    assert(query);
    assert(query_status(query, NULL) == RV_PENDING);
    assert(held.run);
    puts("host retains the admitted compile through process exit");
    return 0;
}
