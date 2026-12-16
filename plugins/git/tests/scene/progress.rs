//! Follow the comparison independently of the signs already on screen.

use super::*;
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Handle, Kind};
use reovim_sdk::{decode, progress::Progress};

pub fn progress(ctx: &dyn Calls, result: Rd) -> Progress {
    let rd = ops::lookup(ctx, result, "progress").unwrap();
    decode(&ops::bytes(ctx, rd).unwrap()).unwrap()
}

// Read progress only at the start and end. Reading a progress cell
// advances the work, so polling it would hide a stopped scheduler.
pub struct Comparison {
    host: Rc<Host>,
    result: Rd,
    node: Rd,
    watch: Handle,
    cursor: u64,
}

impl Comparison {
    pub fn started(scene: &Scene, draft: Rd) -> Self {
        let ctx = scene.host.own();
        let over = ops::lookup(&ctx, draft, "over").unwrap();
        let buffer: Rd = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
        let root = cell::resolve(&ctx, ROOT, "/module/git").unwrap();
        let repos = ops::children(&ctx, root).unwrap();
        let result = repos
            .into_iter()
            .filter(|&rd| {
                ops::info(&ctx, rd).unwrap().apis.contains(&repository::hash())
            })
            .flat_map(|repo| ops::children(&ctx, repo).unwrap())
            .find(|&rd| {
                let state = ops::lookup(&ctx, rd, "state").unwrap();
                let job: result::State =
                    decode(&ops::bytes(&ctx, state).unwrap()).unwrap();
                job.buffer == buffer && !job.ready
            })
            .expect("comparison for this buffer");
        assert_eq!(progress(&ctx, result).total, 0);
        let name = ops::info(&ctx, draft).unwrap().name.unwrap();
        let node =
            cell::resolve(&ctx, ROOT, &format!("/self/git/{name}")).unwrap();
        let watch = ops::watch(&ctx, node).unwrap();
        let (_, cursor) = scene.host.events(0);
        Self { host: scene.host.clone(), result, node, watch, cursor }
    }

    pub fn published(&self) -> bool {
        // The Plugin may still be reading pages after Git finishes.
        let (events, _) = self.host.events(self.cursor);
        if !events.iter().any(|e| e.rd == self.node && e.kind == Kind::Modify) {
            return false;
        }
        let done = progress(&self.host.own(), self.result);
        assert_ne!(done.total, 0);
        assert_eq!(done.done, done.total);
        true
    }

    pub fn closed(&self) -> bool {
        ops::info(&self.host.own(), self.result).is_err()
    }
}

impl Drop for Comparison {
    fn drop(&mut self) {
        ops::close(&self.host.own(), self.watch).unwrap();
    }
}
