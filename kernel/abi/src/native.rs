#![allow(unsafe_code)]
//! The adapter: a C descriptor as `Module` and `Driver`, and the seven
//! calls handed down as an `rv_calls` that lives for one slot call.
//! The only place this workspace calls into C.

use alloc::collections::BTreeSet;
use alloc::ffi::CString;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::cell::RefCell;
use core::ffi::{CStr, c_char, c_void};
use core::ptr;

use reovim_host::native;
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Hash, Kind, Module,
    Out, Rd, Reply, Rights, Token,
};

use crate::{
    ABI, Ctx, MAGIC, PENDING, RvBytes, RvCalls, RvDriver, RvModule, RvReply,
    error_of,
};

// SAFETY: a descriptor and its tables are immutable data, so a `static`
// one is what a C author writes; what `ctx` points at is theirs to guard,
// and the Kernel runs on one thread.
unsafe impl Sync for RvDriver {}
// SAFETY: as above.
unsafe impl Sync for RvModule {}

/// Most bytes one `read` asks a C Driver for.
const READ_MAX: usize = 1 << 20;

/// A C Module: its descriptor and what keeps it loaded.
pub struct Native {
    table: *const RvModule,
    _keep: Rc<dyn Any>,
    #[cfg(feature = "std")]
    jobs: Option<Arc<crate::jobs::Scope>>,
}

/// One of its Drivers.
struct NativeDriver {
    table: *const RvDriver,
    /// Own tokens of writes answered Pending; `done` delivers a count.
    writes: RefCell<BTreeSet<u64>>,
    _keep: Rc<dyn Any>,
}

/// What `rv_calls.ctx` points at during one slot call.
struct Handed<'a> {
    calls: &'a dyn Calls,
    writes: Option<&'a RefCell<BTreeSet<u64>>>,
    /// The last `submit` reply, alive until the next.
    reply: RefCell<Vec<u8>>,
}

/// `module` as a Module and its Drivers, once magic and abi check out;
/// `keep` lives as long as they do.
///
/// # Errors
/// `Invalid` for a wrong magic or abi, a null descriptor or a name
/// that is not UTF-8.
///
/// # Safety
/// `module` must point at a descriptor that stays valid, with its
/// tables and name, while `keep` is alive, and every function it names
/// must follow reovim.h.
pub unsafe fn boot(
    module: *const RvModule,
    keep: Rc<dyn Any>,
) -> Result<(String, Booted), Error> {
    // SAFETY: the caller's contract; null is checked here.
    let table = unsafe { module.as_ref() }.ok_or(Error::Invalid)?;
    if table.magic != MAGIC || table.abi != ABI {
        return Err(Error::Invalid);
    }
    // SAFETY: the descriptor's name, as the contract says.
    let name = unsafe { str_of(table.name) }?.ok_or(Error::Invalid)?;
    let drivers = (0..table.driver_count)
        .map(|i| {
            // SAFETY: `drivers` holds `driver_count` tables.
            let table = unsafe { table.drivers.add(i) };
            let writes = RefCell::new(BTreeSet::new());
            let driver = NativeDriver { table, writes, _keep: keep.clone() };
            Rc::new(driver) as Rc<dyn Driver>
        })
        .collect();
    let module: Rc<dyn Module> = Rc::new(Native {
        table: module,
        _keep: keep,
        #[cfg(feature = "std")]
        jobs: None,
    });
    Ok((String::from(name), Booted { module, drivers }))
}

/// `rv_module_entry`.
type Entry = unsafe extern "C" fn() -> *const RvModule;

/// The Module in the `.rvm` file at `path`, ready for `Kernel::load`;
/// the file stays open as long as the Module.
///
/// # Errors
/// `Invalid` when there is no such file or its descriptor is refused;
/// `Unsupported` when the loader refuses the file or it exports no
/// entry, and where nothing can be loaded.
pub fn load(path: &str) -> Result<(String, Booted), Error> {
    let library = native::load(path).map_err(|e| match e {
        reovim_host::Error::NotFound => Error::Invalid,
        _ => Error::Unsupported,
    })?;
    let symbol = native::entry(&library).map_err(|_| Error::Unsupported)?;
    // SAFETY: the symbol is `rv_module_entry` of a file the caller
    // trusts, and the library is kept as long as the Module.
    let entry: Entry = unsafe { core::mem::transmute(symbol) };
    // SAFETY: as above.
    let descriptor = unsafe { entry() };
    // SAFETY: as above.
    unsafe { boot(descriptor, Rc::new(library)) }
}

/// Load a trusted native Module with shared hosted owned-work admission.
///
/// `rv_module_bind_jobs`, when present, receives a capability outside the
/// wire and Kernel calls. No binding is inferred for an untrusted caller.
///
/// ```no_run
/// let (_name, _module) =
///     reovim_kernel_abi::load_with_jobs("syntax.rvm", None)?;
/// # Ok::<(), reovim_kernel_interface::Error>(())
/// ```
///
/// # Errors
/// As [`load`]; Unsupported without the hosted work backend, or the native
/// binder's refusal. A prior live binding may refuse with Busy.
pub fn load_with_jobs(
    path: &str,
    wake: Option<reovim_host::wake::Sender>,
) -> Result<(String, Booted), Error> {
    #[cfg(feature = "std")]
    return load_jobs(path, wake);
    #[cfg(not(feature = "std"))]
    {
        let _ = (path, wake);
        Err(Error::Unsupported)
    }
}

#[cfg(feature = "std")]
fn load_jobs(
    path: &str,
    wake: Option<reovim_host::wake::Sender>,
) -> Result<(String, Booted), Error> {
    let library = Arc::new(native::load(path).map_err(|e| match e {
        reovim_host::Error::NotFound => Error::Invalid,
        _ => Error::Unsupported,
    })?);
    let entry = native::entry(&library).map_err(|_| Error::Unsupported)?;
    // SAFETY: the trusted native entry is pinned by library.
    let entry: Entry = unsafe { core::mem::transmute(entry) };
    // SAFETY: as above.
    let descriptor = unsafe { entry() };
    let binder = native::symbol(&library, c"rv_module_bind_jobs");
    let Ok(binder) = binder else {
        // SAFETY: the validated trusted descriptor keeps its library pin.
        return unsafe { boot(descriptor, Rc::new(library)) };
    };
    // SAFETY: this optional symbol follows reovim-work.h.
    let binder: crate::work::BindJobs = unsafe { core::mem::transmute(binder) };
    // SAFETY: the library is a trusted work-capable native provider.
    unsafe { boot_with_jobs(descriptor, library, binder, wake) }
}

/// Bind native owned work while keeping its code/data alive through cleanup.
///
/// See [`load_with_jobs`] for the hosted loader. The C work contract owns
/// descriptor transfer, cancellation and nonblocking finalization rules.
///
/// # Errors
/// As [`boot`], the binder's refusal, or Unsupported without hosted work.
///
/// # Safety
/// `module` obeys [`boot`]; `keep` pins its code/data, and `bind` follows
/// reovim-work.h. In particular, private work contains no borrowed Context,
/// cancellation is nonblocking, and stop is safe on the final owner's thread.
pub unsafe fn boot_with_jobs(
    module: *const RvModule,
    keep: Arc<dyn Any + Send + Sync>,
    bind: crate::work::BindJobs,
    wake: Option<reovim_host::wake::Sender>,
) -> Result<(String, Booted), Error> {
    #[cfg(feature = "std")]
    // SAFETY: this function's caller establishes the native work contract.
    return unsafe { bound(module, keep, bind, wake) };
    #[cfg(not(feature = "std"))]
    {
        let _ = (module, keep, bind, wake);
        Err(Error::Unsupported)
    }
}

#[cfg(feature = "std")]
unsafe fn bound(
    module: *const RvModule,
    keep: Arc<dyn Any + Send + Sync>,
    bind: crate::work::BindJobs,
    wake: Option<reovim_host::wake::Sender>,
) -> Result<(String, Booted), Error> {
    // SAFETY: validation precedes any native binding or callback.
    let (name, booted) = unsafe { boot(module, Rc::new(keep.clone())) }?;
    // SAFETY: boot validated this descriptor while keep pins it.
    let scope = crate::jobs::Scope::new(unsafe { &*module }, keep, wake);
    // SAFETY: bind copies the table; scope stays pinned by every owner/job.
    let table = scope.table();
    let reply = unsafe { bind(&raw const table) };
    if reply.status != 0 {
        return Err(error_of(reply.status));
    }
    scope.bound();
    let owner: Rc<dyn Any> = Rc::new(crate::jobs::Owner(scope.clone()));
    let mut drivers = booted.drivers;
    for (index, driver) in drivers.iter_mut().enumerate() {
        // SAFETY: boot validated the immutable driver table bounds.
        let table = unsafe { (*module).drivers.add(index) };
        *driver = Rc::new(NativeDriver {
            table,
            writes: RefCell::new(BTreeSet::new()),
            _keep: owner.clone(),
        });
    }
    let module =
        Rc::new(Native { table: module, _keep: owner, jobs: Some(scope) });
    Ok((name, Booted { module, drivers }))
}

/// A C string as `&str`; null is `None`.
///
/// # Safety
/// `p` is null or NUL-terminated and alive for `'a`.
unsafe fn str_of<'a>(p: *const c_char) -> Result<Option<&'a str>, Error> {
    if p.is_null() {
        return Ok(None);
    }
    // SAFETY: as above.
    let text =
        unsafe { CStr::from_ptr(p) }.to_str().map_err(|_| Error::Invalid)?;
    Ok(Some(text))
}

/// `rv_bytes` as a slice.
///
/// # Safety
/// `b` is none or points at `len` readable bytes alive for `'a`.
const unsafe fn slice_of<'a>(b: RvBytes) -> &'a [u8] {
    if b.ptr.is_null() {
        return &[];
    }
    // SAFETY: as above.
    unsafe { core::slice::from_raw_parts(b.ptr, b.len) }
}

/// The `Handed` behind an `rv_calls.ctx`.
///
/// # Safety
/// `p` came from `table_of` during the slot call still running.
const unsafe fn handed<'a>(p: Ctx) -> &'a Handed<'a> {
    // SAFETY: as above.
    unsafe { &*p.cast::<Handed<'a>>().cast_const() }
}

const fn answer(result: Result<u64, Error>) -> RvReply {
    match result {
        Ok(value) => RvReply::ok(value),
        Err(error) => RvReply::err(error),
    }
}

fn reply<T>(r: RvReply, f: impl FnOnce(u64) -> Result<T, Error>) -> Reply<T> {
    match r.status {
        0 => Reply::Ready(f(r.value)),
        PENDING => Reply::Pending(Token(r.value)),
        status => Reply::err(error_of(status)),
    }
}

unsafe extern "C" fn register(
    p: Ctx,
    driver: u32,
    parent: u64,
    name: *const c_char,
) -> RvReply {
    // SAFETY: `p` and `name` are what reovim.h says for this call.
    let (h, name) = unsafe { (handed(p), str_of(name)) };
    let name = match name {
        Ok(name) => name,
        Err(error) => return RvReply::err(error),
    };
    answer(h.calls.register(DriverId(driver), Rd(parent), name).map(|rd| rd.0))
}

unsafe extern "C" fn name(p: Ctx, rd: u64, name: *const c_char) -> RvReply {
    // SAFETY: as `register`.
    let (h, name) = unsafe { (handed(p), str_of(name)) };
    let name = match name {
        Ok(name) => name,
        Err(error) => return RvReply::err(error),
    };
    answer(h.calls.name(Rd(rd), name).map(|()| 0))
}

unsafe extern "C" fn report(
    p: Ctx,
    rd: u64,
    flags: u32,
    apis: *const RvBytes,
    count: usize,
) -> RvReply {
    // SAFETY: `apis` holds `count` entries, each as `slice_of` needs.
    let (h, apis) = unsafe {
        let apis = if count == 0 {
            &[]
        } else {
            core::slice::from_raw_parts(apis, count)
        };
        (handed(p), apis)
    };
    let decls: Result<Vec<Decl>, Error> = apis
        .iter()
        // SAFETY: as above.
        .map(|b| Decl::parse(unsafe { slice_of(*b) }))
        .collect();
    let flags = Flags::from_bits(flags).ok_or(Error::Invalid);
    let result = decls.and_then(|decls| h.calls.report(Rd(rd), flags?, &decls));
    answer(result.map(|()| 0))
}

unsafe extern "C" fn unregister(p: Ctx, rd: u64) -> RvReply {
    // SAFETY: as `register`.
    let h = unsafe { handed(p) };
    answer(h.calls.unregister(Rd(rd)).map(|()| 0))
}

unsafe extern "C" fn changed(p: Ctx, rd: u64, kind: u32) -> RvReply {
    // SAFETY: as `register`.
    let h = unsafe { handed(p) };
    let kind = match kind {
        0 => Kind::Modify,
        1 => Kind::Attrib,
        _ => return RvReply::err(Error::Invalid),
    };
    answer(h.calls.changed(Rd(rd), kind).map(|()| 0))
}

unsafe extern "C" fn done(
    p: Ctx,
    token: u64,
    status: u32,
    out: RvBytes,
) -> RvReply {
    // SAFETY: as `register`; `out` as `slice_of` needs.
    let (h, out) = unsafe { (handed(p), slice_of(out)) };
    let write = h.writes.is_some_and(|w| w.borrow_mut().remove(&token));
    let outcome = match (status, write) {
        (0, true) => Ok(Out::Len(u32::try_from(out.len()).unwrap_or(u32::MAX))),
        (0, false) => Ok(Out::Bytes(out.to_vec())),
        (status, _) => Err(error_of(status)),
    };
    answer(h.calls.done(Token(token), outcome).map(|()| 0))
}

unsafe extern "C" fn open(p: Ctx, rd: u64, rights: u32) -> RvReply {
    // SAFETY: as `register`.
    let h = unsafe { handed(p) };
    let rights = Rights::from_bits(rights).ok_or(Error::Invalid);
    answer(rights.and_then(|r| h.calls.open(Rd(rd), r)).map(|h| h.0))
}

unsafe extern "C" fn submit(p: Ctx, op: RvBytes, out: *mut RvBytes) -> RvReply {
    // SAFETY: as `register`; `op` as `slice_of` needs.
    let (h, op) = unsafe { (handed(p), slice_of(op)) };
    let Some((_, Message::Request(op))) = wire::decode(op) else {
        return RvReply::err(Error::Invalid);
    };
    let bytes = wire::encode(0, &Message::Reply(h.calls.submit(op)));
    let mut reply = h.reply.borrow_mut();
    *reply = bytes;
    if !out.is_null() {
        // SAFETY: `out` is the caller's writable `rv_bytes`.
        unsafe { *out = RvBytes::of(&reply) };
    }
    RvReply::ok(0)
}

/// The `rv_calls` over `h`, valid while `h` is.
fn table_of(h: &Handed<'_>) -> RvCalls {
    RvCalls {
        ctx: ptr::from_ref(h).cast_mut().cast::<c_void>(),
        register_: Some(register),
        name: Some(name),
        report: Some(report),
        unregister: Some(unregister),
        changed: Some(changed),
        done: Some(done),
        open: Some(open),
        submit: Some(submit),
    }
}

impl Module for Native {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        // SAFETY: the descriptor lives while `_keep` does.
        let table = unsafe { &*self.table };
        let Some(start) = table.start else { return Err(Error::Unsupported) };
        let h = Handed {
            calls: ctx,
            writes: None,
            reply: RefCell::new(Vec::new()),
        };
        let k = table_of(&h);
        // SAFETY: `k` lives for this call, as reovim.h says.
        let r = unsafe { start(table.ctx, &raw const k, home.0) };
        // A start cannot wait: there is no token for the loader to ask.
        match reply(r, |_| Ok(())) {
            Reply::Ready(result) => result,
            Reply::Pending(_) => Err(Error::Invalid),
        }
    }

    fn stop(&self) {
        #[cfg(feature = "std")]
        if let Some(jobs) = &self.jobs {
            jobs.close();
            return;
        }
        // SAFETY: as `start`.
        let table = unsafe { &*self.table };
        if let Some(stop) = table.stop {
            // SAFETY: as `start`.
            unsafe { stop(table.ctx) };
        }
    }
}

impl NativeDriver {
    /// One slot call with the calls handed down; `None` for an empty
    /// slot.
    fn with(
        &self,
        ctx: &dyn Calls,
        slot: impl FnOnce(&RvDriver, *const RvCalls) -> Option<RvReply>,
    ) -> Option<RvReply> {
        // SAFETY: the table lives while `_keep` does.
        let table = unsafe { &*self.table };
        let writes = Some(&self.writes);
        let h = Handed { calls: ctx, writes, reply: RefCell::new(Vec::new()) };
        let k = table_of(&h);
        slot(table, &raw const k)
    }
}

/// What a slot answered; an empty slot is `Unsupported`.
fn slot<T>(
    r: Option<RvReply>,
    f: impl FnOnce(u64) -> Result<T, Error>,
) -> Reply<T> {
    r.map_or(Reply::err(Error::Unsupported), |r| reply(r, f))
}

fn count(n: u64) -> Result<usize, Error> {
    usize::try_from(n).map_err(|_| Error::Invalid)
}

impl Driver for NativeDriver {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        let Ok(name) = CString::new(name) else {
            return Reply::err(Error::Invalid);
        };
        // SAFETY: the slot's contract; `name` lives for the call.
        let r = self.with(ctx, |t, k| {
            t.lookup.map(|f| unsafe { f(t.ctx, k, rd.0, name.as_ptr()) })
        });
        slot(r, |v| Ok(Rd(v)))
    }

    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        // SAFETY: the slot's contract.
        let r = self.with(ctx, |t, k| {
            t.open.map(|f| unsafe { f(t.ctx, k, rd.0, rights.bits()) })
        });
        slot(r, Ok)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let mut buf = alloc::vec![0u8; len.min(READ_MAX)];
        let (ptr, len) = (buf.as_mut_ptr(), buf.len());
        // SAFETY: `buf` is writable for `len` bytes during the call.
        let r = self.with(ctx, |t, k| {
            t.read.map(|f| unsafe { f(t.ctx, k, h, at, ptr, len) })
        });
        match slot(r, count) {
            Reply::Ready(Ok(n)) if n <= len => {
                buf.truncate(n);
                Reply::ok(buf)
            }
            Reply::Ready(Ok(_)) => Reply::err(Error::Invalid),
            Reply::Ready(Err(error)) => Reply::err(error),
            Reply::Pending(token) => Reply::Pending(token),
        }
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        // SAFETY: the slot's contract; `buf` lives for the call.
        let r = self.with(ctx, |t, k| {
            t.write.map(|f| unsafe { f(t.ctx, k, h, at, RvBytes::of(buf)) })
        });
        let got = slot(r, count);
        if let Reply::Pending(token) = got {
            self.writes.borrow_mut().insert(token.0);
        }
        got
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let mut out = RvBytes::NONE;
        let (input, o) = (RvBytes::of(input), &raw mut out);
        // SAFETY: the slot's contract; `out` is ours to be written.
        let r = self.with(ctx, |t, k| {
            t.call.map(|f| unsafe { f(t.ctx, k, h, api.0, method, input, o) })
        });
        // SAFETY: `out` is Driver-owned and alive until the next slot call.
        slot(r, |_| Ok(unsafe { slice_of(out) }.to_vec()))
    }

    fn watch(&self, ctx: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        // SAFETY: the slot's contract.
        let r = self.with(ctx, |t, k| {
            t.watch.map(|f| unsafe { f(t.ctx, k, rd.0, u32::from(on)) })
        });
        slot(r, |_| Ok(()))
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        // SAFETY: the slot's contract.
        let r =
            self.with(ctx, |t, k| t.close.map(|f| unsafe { f(t.ctx, k, h) }));
        slot(r, |_| Ok(()))
    }
}
