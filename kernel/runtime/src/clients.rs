//! A Client as the rest of the tree sees it: what it is, that it quit,
//! and how long a read of its own tree waits for it.

use reovim_kernel_interface::{
    Caller, Error, Flags, Kind, ModuleId, Op, Out, Rd, Reply, Rights, Token,
};

use crate::kernel::{Kernel, State};
use crate::log::WARN;
use crate::table::{Node, Owner};

/// Clock units, which are nanoseconds, a read waits for a Client: long
/// past any answer of one that runs, short enough for a person to wait.
const READ_LIMIT: u64 = 2_000_000_000;

impl Kernel {
    /// Name what `client` is, as the cell `role` under its client rd.
    /// The first name stands: a Client that comes back is what it was.
    ///
    /// ```
    /// use reovim_kernel_interface::Op;
    /// use reovim_kernel_runtime::{Heap, Kernel, Limits};
    /// let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    /// let (caller, client) = kernel.connect(kernel.session_new(), b"")?;
    /// kernel.role(client, "cli");
    /// let role = Op::Lookup { rd: client, name: "role".into() };
    /// assert!(matches!(kernel.submit(caller, 1, role),
    ///     reovim_kernel_interface::Reply::Ready(Ok(_))));
    /// # Ok::<(), reovim_kernel_interface::Error>(())
    /// ```
    pub fn role(&self, client: Rd, role: &str) {
        self.refresh();
        let now = self.now();
        let mut s = self.state.borrow_mut();
        if !s.table.exists(client) || s.table.child(client, "role").is_some() {
            return;
        }
        let owner = Owner::Kernel(Node::Cell);
        let rd = s.table.insert(client, Some("role"), owner, Flags::READ, now);
        s.cells.insert(rd, role.as_bytes().to_vec());
        s.emit(client, Kind::Create, Some(rd));
    }

    /// A warning in the log from the program the Kernel runs in, which
    /// is no caller; `mark` says who wrote it.
    ///
    /// ```
    /// use reovim_kernel_interface::{Op, Out, Reply, Rights};
    /// use reovim_kernel_runtime::{Heap, Kernel, LOG, Limits};
    /// let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    /// kernel.warn("start", "a module did not load");
    /// let (caller, _) = kernel.connect(kernel.session_new(), b"")?;
    /// let open = Op::Open { rd: LOG, rights: Rights::READ };
    /// let Reply::Ready(Ok(Out::Handle(h))) =
    ///     kernel.submit(caller, 1, open) else { panic!() };
    /// let read = Op::Read { h, at: 1, len: 4096 };
    /// let Reply::Ready(Ok(Out::Bytes(log))) =
    ///     kernel.submit(caller, 2, read) else { panic!() };
    /// assert!(log.windows(5).any(|bytes| bytes == b"start"));
    /// # Ok::<(), reovim_kernel_interface::Error>(())
    /// ```
    pub fn warn(&self, mark: &str, text: &str) {
        self.refresh();
        self.state.borrow_mut().log(mark, WARN, text.into());
    }

    /// The Client said it quits: nobody comes back for this caller, so
    /// it ends with its link as an unnamed one does.
    pub(crate) fn leaving(&self, caller: Caller) {
        if let Some(state) = self.state.borrow_mut().callers.get_mut(&caller) {
            state.credential.clear();
        }
    }

    /// `Ask`, with the end of a read whose Client let the limit pass.
    /// The Driver's later answer finds no wait and is dropped there.
    pub(crate) fn asked(
        &self,
        caller: Caller,
        token: Token,
    ) -> Result<Reply<Out>, Error> {
        let now = self.now();
        let mut s = self.state.borrow_mut();
        let late = |since: u64| now.saturating_sub(since) >= READ_LIMIT;
        let Some(wait) = s.pending.overdue(caller, token, late) else {
            return s.pending.ask(caller, token);
        };
        let Some(h) = wait.handle else { return Err(Error::Busy) };
        if let Some(slot) = s.handles.get_mut(&h) {
            slot.pending = slot.pending.saturating_sub(1);
        }
        if wait.opening {
            s.handles.remove(&h);
        }
        Err(Error::Busy)
    }

    /// The Client whose tree `op` only reads. Anything that may change
    /// it waits for as long as it takes.
    pub(crate) fn reads_client(&self, op: &Op) -> Option<ModuleId> {
        let s = self.state.borrow();
        let rd = match op {
            Op::Lookup { rd, .. } | Op::Children { rd } => Some(*rd),
            Op::Open { rd, rights } if !rights.contains(Rights::WRITE) => {
                Some(*rd)
            }
            Op::Read { h, .. } => s.handles.get(h).map(|slot| slot.rd),
            Op::Call { h, api, method, .. } => s
                .decls
                .get(api)
                .and_then(|decl| decl.method(*method))
                .filter(|method| method.right == Rights::READ)
                .and_then(|_| s.handles.get(h).map(|slot| slot.rd)),
            _ => None,
        };
        match s.table.get(rd?).ok()?.owner {
            Owner::Driver { module, .. } if of_client(&s, module) => {
                Some(module)
            }
            _ => None,
        }
    }
}

/// Whether `module` stands for a Client: Drivers on a link, which
/// `Kernel::attach` gives no Module.
pub fn of_client(s: &State, module: ModuleId) -> bool {
    s.modules.get(module.0 as usize).is_some_and(|m| m.module.is_none())
}
