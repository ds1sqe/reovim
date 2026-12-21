//! A byte source whose durable completion a test controls explicitly.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights, part,
};
use reovim_sdk::{encode, store};

/// A source with one outstanding replacement and an injected outcome.
///
/// ```ignore
/// let source = SaveSource::new(b"before\n");
/// rig.load("controlled", source.booted())?;
/// source.complete(Ok(()));
/// ```
pub struct SaveSource {
    home: Cell<Rd>,
    bytes: RefCell<Vec<u8>>,
    pending: RefCell<Option<Vec<u8>>>,
    result: RefCell<Option<Result<(), Error>>>,
}

impl SaveSource {
    /// Start with these bytes; no replacement is outstanding.
    /// See [`Self`] for an example.
    #[must_use]
    pub fn new(bytes: &[u8]) -> Rc<Self> {
        Rc::new(Self {
            home: Cell::new(Rd(0)),
            bytes: RefCell::new(bytes.to_vec()),
            pending: RefCell::new(None),
            result: RefCell::new(None),
        })
    }

    /// Load this source under a module name; its `file` child is editable.
    /// See [`Self`] for an example.
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: vec![self.clone()] }
    }

    /// Inject a completion. Success installs the captured bytes.
    ///
    /// See [`Self`] for an example.
    ///
    /// # Panics
    /// If no replacement is outstanding.
    pub fn complete(&self, result: Result<(), Error>) {
        let bytes = self.pending.borrow_mut().take().expect("save started");
        if result.is_ok() {
            self.bytes.replace(bytes);
        }
        self.result.replace(Some(result));
    }

    /// Whether a replacement is awaiting injected completion.
    /// See [`Self`] for an example of completing it.
    #[must_use]
    pub fn started(&self) -> bool {
        self.pending.borrow().is_some()
    }

    /// The current durable bytes. See [`Self`] for an example.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.borrow().clone()
    }
}

impl Module for SaveSource {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.home.set(home);
        let file = ctx.register(DriverId(0), home, Some("file"))?;
        ctx.report(file, Flags::READ.union(Flags::WRITE), &[store::decl()])
    }
}

impl Driver for SaveSource {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let is_file = reovim_sdk::ops::info(ctx, Rd(h))
            .is_ok_and(|info| info.name.as_deref() == Some("file"));
        if is_file {
            return Reply::ok(part(&self.bytes.borrow(), at, len));
        }
        let result = *self.result.borrow();
        let error = result
            .and_then(Result::err)
            .map_or_else(String::new, |error| format!("{error:?}"));
        let status = store::Status {
            directory: String::new(),
            partial: String::new(),
            done: result.is_some(),
            error,
        };
        Reply::ok(part(&encode(&status), at, len))
    }

    fn write(
        &self,
        _: &dyn Calls,
        _: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
        if at != 0 || self.pending.borrow().is_some() {
            return Reply::err(Error::Busy);
        }
        self.bytes.replace(bytes.to_vec());
        Reply::ok(bytes.len())
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        _: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        store::dispatch(self, ctx, Rd(h), number, input).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        let job = reovim_sdk::ops::info(ctx, Rd(h))
            .is_ok_and(|info| info.name.is_none());
        if job {
            return ctx.unregister(Rd(h)).into();
        }
        Reply::ok(())
    }
}

impl store::Api for SaveSource {
    fn start(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        if self.pending.borrow().is_some() {
            return Err(Error::Busy);
        }
        let job = ctx.register(DriverId(0), self.home.get(), None)?;
        ctx.report(job, Flags::READ, &[])?;
        self.result.replace(None);
        self.pending.replace(Some(bytes));
        Ok(job)
    }
}
