//! One admitted retirement is applied before the slot's outcome publication.
use crate::Kernel;
use crate::table::Owner;
use reovim_kernel_interface::{ModuleId, Rd};

impl Kernel {
    pub(crate) fn retire_returned(&self, module: ModuleId, rd: Rd) {
        let mut state = self.state.borrow_mut();
        let parent = state
            .table
            .get(rd)
            .ok()
            .filter(|entry| {
                matches!(entry.owner, Owner::Driver { module: owner, .. }
                if owner == module)
            })
            .and_then(|entry| entry.parent);
        if let Some(parent) = parent {
            state.unregister(rd, parent);
        }
    }
}
