//! A caller of the app's own on the Kernel in its process. It has no
//! link, and so no session: every session is asked what its Client
//! serves, and nobody would answer for this one.

use std::ops::Deref;

use reovim_kernel_interface::{
    Caller, Error, Handle, Op, Out, Rd, Reply, Rights,
};
use reovim_kernel_runtime::{Kernel, ROOT};

pub struct Own<K: Deref<Target = Kernel>> {
    kernel: K,
    caller: Caller,
    seq: u64,
}

impl<K: Deref<Target = Kernel>> Own<K> {
    pub fn new(kernel: K) -> Self {
        let caller = kernel.caller_new();
        Self { kernel, caller, seq: 0 }
    }

    /// One op, which the Kernel answers at once.
    pub fn step(&mut self, op: Op) -> Result<Out, Error> {
        self.seq += 1;
        match self.kernel.submit(self.caller, self.seq, op) {
            Reply::Ready(result) => result,
            Reply::Pending(_) => Err(Error::Unsupported),
        }
    }

    /// `/sys/<name>`, opened; `name` may be a path, as `limit/reentry`.
    pub fn open(
        &mut self,
        name: &str,
        rights: Rights,
    ) -> Result<Handle, Error> {
        let mut rd = self.child(ROOT, "sys")?;
        for part in name.split('/') {
            rd = self.child(rd, part)?;
        }
        match self.step(Op::Open { rd, rights })? {
            Out::Handle(h) => Ok(h),
            _ => Err(Error::Invalid),
        }
    }

    fn child(&mut self, rd: Rd, name: &str) -> Result<Rd, Error> {
        match self.step(Op::Lookup { rd, name: name.to_string() })? {
            Out::Rd(child) => Ok(child),
            _ => Err(Error::Invalid),
        }
    }
}

impl<K: Deref<Target = Kernel>> Drop for Own<K> {
    fn drop(&mut self) {
        self.kernel.caller_end(self.caller);
    }
}
