/* Trusted composition binding; never a wire operation or rv_calls extension. */
#ifndef REOVIM_WORK_H
#define REOVIM_WORK_H
#include "reovim.h"

#define RV_JOBS_ABI 1u

/* Owned private work, not an rv_calls/Kernel/Client context. On successful
 * start the executor owns data until poll transfers this descriptor back,
 * or release discards it. run executes once on a hosted job thread. cancel
 * may run concurrently and must only signal cancellation without waiting.
 * drop destroys data exactly once, after run and every cancel callback end.
 * run/drop must not call the Kernel or Client. Module code/data remains
 * pinned until the descriptor is destroyed or returned to its live owner.
 * bytes accounts for admitted owned input; the Module bounds its result. */
typedef struct rv_owned_work {
    void *data;
    uint64_t bytes;
    rv_reply (*run)(void *data);
    void (*cancel)(void *data);
    void (*drop)(void *data);
} rv_owned_work;

/* Copy this table during binding; do not retain the table pointer.
 * start returns OK/job-id only after taking the descriptor; on refusal the
 * caller still owns it and run is never called. poll returns PENDING while
 * running with an empty out descriptor. A completed poll removes the job,
 * returns run's reply (possibly PENDING) with a nonempty out descriptor and writes
 * the owned descriptor to out (also for a completed error). INVALID/CLOSED
 * without an out descriptor transfers nothing. Poll never waits or runs work.
 * release signals cancel and discards observation without joining; the
 * executor destroys its descriptor after run returns. cancel alone keeps
 * observation. Neither callback invokes Module code under its registry lock.
 * At most64 retained jobs/64MiB input belong to a binding, sharing the hosted
 * job backend's global running bounds. No job runs inline on refusal. */
typedef struct rv_jobs {
    uint32_t abi;
    void *ctx;
    rv_reply (*start)(void *ctx, const rv_owned_work *work);
    rv_reply (*poll)(void *ctx, uint64_t id, rv_owned_work *out);
    rv_reply (*cancel)(void *ctx, uint64_t id);
    rv_reply (*release)(void *ctx, uint64_t id);
} rv_jobs;

/* Optional export, called only by trusted assembly before Module start.
 * It copies/validates the capability and refuses a live prior binding with
 * BUSY. It starts no work. Kernel/Driver ABI1 remains unchanged. A binding's
 * last owner closes admission, cancels/discards work without waiting, then
 * stops the Module only after all slots/jobs/cancel callbacks end. stop must
 * tolerate that final thread and may not join/wait; it clears this binding.
 * A later incarnation cannot start while an old binding remains live.
 * A Module without a binding reports Unsupported; no inline fallback. */
rv_reply rv_module_bind_jobs(const rv_jobs *jobs);
#endif
