/* One immutable capability per live native Module incarnation. */
#include <string.h>
#include "work.h"

static rv_jobs jobs;

rv_reply rv_module_bind_jobs(const rv_jobs *bound) {
    if (jobs.ctx) return (rv_reply){RV_BUSY, 0};
    if (!bound || bound->abi != RV_JOBS_ABI || !bound->ctx ||
        !bound->start || !bound->poll || !bound->cancel || !bound->release)
        return (rv_reply){RV_INVALID, 0};
    jobs = *bound;
    return (rv_reply){RV_OK, 0};
}

int work_available(void) { return jobs.ctx != NULL; }

rv_reply work_start(const rv_owned_work *work) {
    return jobs.ctx ? jobs.start(jobs.ctx, work)
                    : (rv_reply){RV_UNSUPPORTED, 0};
}

rv_reply work_poll(uint64_t id, rv_owned_work *out) {
    *out = (rv_owned_work){0};
    return jobs.ctx ? jobs.poll(jobs.ctx, id, out)
                    : (rv_reply){RV_UNSUPPORTED, 0};
}

void work_release(uint64_t id) {
    if (id && jobs.ctx) (void)jobs.release(jobs.ctx, id);
}

void work_stop(void) { memset(&jobs, 0, sizeof jobs); }
