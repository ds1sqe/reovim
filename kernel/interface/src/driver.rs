//! The two sides of the contract: what a Driver answers and what a
//! Module may ask the Kernel. Seven slots, seven calls, never more.
//!
//! With them the checks a tree makes before a slot and the two cuts a
//! cell's bytes take, which the Kernel and a Client's Host spell one
//! way and not two.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::decl::Decl;
use crate::op::{Op, Out};
use crate::types::{
    DriverId, Error, Flags, Handle, Hash, Kind, Outcome, Rd, Reply, Rights,
    Token,
};
use crate::value;

/// The fixed ops one Driver serves. Every slot defaults to `Unsupported`,
/// so a Driver leaves a slot empty by not writing it.
///
/// `ctx` is the Kernel as seen by the Driver's Module. The `u64` handle
/// in `open` and after is the Driver's own value; the Kernel maps its
/// `Handle` to it. A slot may block.
/// An executor may serve same-chain callbacks while a resource call waits.
/// Release private locks and borrows before calling another resource, and
/// revalidate local state after the call returns.
///
/// Any slot may answer `Pending`: the token is the Driver's own value,
/// unique among its outstanding ones, and `done` names it again with
/// the `Out` its op answers — `Rd` for `lookup` a name, `Rds` for
/// `lookup` the whole listing, `Handle` for `open`, `Bytes` for `read`
/// and `call`, `Len` for `write`. `watch` and `close` need no token:
/// the Kernel's answer to either does not depend on the slot's, so a
/// `Pending` from them is discarded with the rest of the reply.
#[allow(unused_variables)]
pub trait Driver {
    /// Register the child `name` under `rd` and return it. An empty
    /// name means "register all children now". Return `Unsupported`
    /// for standing children. Other errors refuse the listing, even
    /// after partial registration. The next request tries again.
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        Reply::err(Error::Unsupported)
    }

    /// Open `rd` with `rights`, already capped by the Kernel.
    ///
    /// A `Pending` here is finished by a `done` carrying
    /// `Ok(Out::Handle(Handle(cookie)))`: this Driver's own value in
    /// the one `Out` that holds one, since the Kernel's handle does
    /// not exist for the Driver to name. The Kernel writes the cookie
    /// into the slot the wait made and answers the caller with that
    /// handle instead.
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        Reply::err(Error::Unsupported)
    }

    /// Up to `len` bytes at `at`; an empty answer is end of content.
    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        Reply::err(Error::Unsupported)
    }

    /// Accept bytes at `at`; answer how many.
    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        Reply::err(Error::Unsupported)
    }

    /// Run a declared method; the Kernel has checked hash, method, right
    /// and input fit. The Kernel checks the output against its declared type.
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        Reply::err(Error::Unsupported)
    }

    /// Hint: someone started or stopped watching `rd`.
    ///
    /// Every watch that ends is told here, a close included: closing a
    /// watching handle implies unwatch, as [`Op::Close`]'s own doc
    /// says, and the Driver is told of that one as it is told of every
    /// other. So a Driver that counts what it is told reaches zero
    /// whichever way the last watcher goes. The count is of watches on
    /// `rd` and not of handles: two on one rd are two hints.
    fn watch(&self, ctx: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        Reply::err(Error::Unsupported)
    }

    /// The handle is done.
    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        Reply::err(Error::Unsupported)
    }
}

/// The rd's flags cap the asked rights; asking nothing is `Denied` too.
#[must_use]
pub fn allows(flags: Flags, rights: Rights) -> bool {
    let access = rights.bits() & !Rights::LINK.bits();
    access != 0
        && Flags::from_bits(access).is_some_and(|asked| flags.contains(asked))
}

/// What a tree checks before [`Driver::call`], which is written
/// trusting it: the rd offers the api, the declaration has the method,
/// the handle holds its right, the input fits.
///
/// # Errors
/// `Unsupported` for an api the rd does not offer or a method the
/// declaration has not, `Denied` for a right the handle lacks,
/// `Invalid` for an input that is not one value of the method's type.
pub fn check_call(
    rights: Rights,
    offered: &[Hash],
    decls: &BTreeMap<Hash, Decl>,
    api: Hash,
    method: u16,
    input: &[u8],
) -> Result<(), Error> {
    if !offered.contains(&api) {
        return Err(Error::Unsupported);
    }
    let decl = decls.get(&api).ok_or(Error::Unsupported)?;
    let method = decl.method(method).ok_or(Error::Unsupported)?;
    if !rights.contains(method.right) {
        return Err(Error::Denied);
    }
    if !value::fits(input, &method.input) {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// What a tree checks after [`Driver::call`]: the reply is exactly one
/// value of the method's output type.
///
/// ```
/// use reovim_kernel_interface::{Error, Hash, check_reply};
/// assert_eq!(check_reply(&Default::default(), Hash(0), 0, &[]),
///            Err(Error::Invalid));
/// ```
///
/// # Errors
/// `Invalid` for an unknown api or method, or a reply that is not one
/// value of the method's output type.
pub fn check_reply(
    decls: &BTreeMap<Hash, Decl>,
    api: Hash,
    method: u16,
    reply: &[u8],
) -> Result<(), Error> {
    let decl = decls.get(&api).ok_or(Error::Invalid)?;
    let method = decl.method(method).ok_or(Error::Invalid)?;
    if !value::fits(reply, &method.output) {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Up to `len` bytes of `bytes` from `at`, or as many as there are:
/// what a cell answers a read at an offset with.
#[must_use]
pub fn part(bytes: &[u8], at: u64, len: usize) -> Vec<u8> {
    let start = usize::try_from(at).unwrap_or(usize::MAX).min(bytes.len());
    let end = start.saturating_add(len).min(bytes.len());
    bytes[start..end].to_vec()
}

/// `draft` with its `len` bytes from `at` replaced by `text`: what a
/// cell takes a write at an offset as.
///
/// # Errors
/// `Invalid` when that range is not inside `draft`.
pub fn spliced(
    draft: &[u8],
    at: u64,
    len: u64,
    text: &[u8],
) -> Result<Vec<u8>, Error> {
    let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
    let len = usize::try_from(len).map_err(|_| Error::Invalid)?;
    let end = at.checked_add(len).ok_or(Error::Invalid)?;
    if end > draft.len() {
        return Err(Error::Invalid);
    }
    let mut out = draft[..at].to_vec();
    out.extend_from_slice(text);
    out.extend_from_slice(&draft[end..]);
    Ok(out)
}

/// What a Module may ask the Kernel. The Kernel builds one per Module,
/// so a Driver cannot speak for another Module.
pub trait Calls {
    /// Create a Resource served by `driver` under `parent`.
    ///
    /// # Errors
    /// `Denied` unless the parent is served by this Module or is a Kernel
    /// Container flagged WRITE for it; `Invalid` for a bad or taken name.
    fn register(
        &self,
        driver: DriverId,
        parent: Rd,
        name: Option<&str>,
    ) -> Result<Rd, Error>;

    /// Set or clear the name; the parent's watchers get `Move`.
    ///
    /// # Errors
    /// `Denied` unless this Module serves `rd`; `Invalid` for a bad name.
    fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error>;

    /// Change flags and offered apis; watchers get `Attrib`.
    ///
    /// # Errors
    /// `Denied` unless this Module serves `rd`; `Invalid` for a
    /// declaration out of bounds, a hash collision, or different bytes for
    /// an api name and version already reported to the Kernel.
    fn report(&self, rd: Rd, flags: Flags, apis: &[Decl]) -> Result<(), Error>;

    /// Remove `rd` and its subtree; each gets `Gone`, the parent
    /// `Delete`.
    ///
    /// # Errors
    /// `Denied` unless this Module serves `rd`. Executors refuse `Busy`
    /// for the Resource currently served by that invocation.
    fn unregister(&self, rd: Rd) -> Result<(), Error>;

    /// After an accepted change: `Modify` or `Attrib`.
    ///
    /// # Errors
    /// `Denied` unless this Module serves `rd`; `Invalid` for any other
    /// kind.
    fn changed(&self, rd: Rd, kind: Kind) -> Result<(), Error>;

    /// Retire the served Resource after this slot returns, before its reply.
    ///
    /// This records one deferred unregister in the slot's reserved cell;
    /// repeating the same rd is idempotent. Gone/Delete events precede reply
    /// installation, including Pending binding and reported execution loss.
    /// The provider's outcome is preserved subject to ordinary validation.
    /// For example, a vanished file records `ctx.retire(rd)?` then returns
    /// `Err(Error::Gone)`. Local Runtime Calls also defer until slot return.
    /// # Errors
    /// Denied outside this slot's served rd; Unsupported without a Runtime
    /// invocation; normal ownership errors before the request is recorded.
    fn retire(&self, _rd: Rd) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    /// Reserve this slot's token before a possible early completion.
    ///
    /// Worker-scoped Calls reserve at most one unpublished token per slot,
    /// owned by this provider incarnation. A sibling may then call `done`
    /// before this slot returns Pending. Return this same token; reservation
    /// ends on binding, slot retirement or provider retirement. Tokens remain
    /// unique among reservations and outstanding replies. Local Calls need no
    /// reservation for completion after Pending and may return Unsupported.
    /// # Errors
    /// `NoSpace` when reservation capacity is occupied; Invalid for a duplicate
    /// token or a slot that cannot return Pending; Unsupported off a worker.
    fn reserve(&self, _token: Token) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    /// Finish a Pending reply this Module's Driver gave.
    ///
    /// # Errors
    /// `Invalid` when no such token is outstanding or reserved. An early
    /// completion requires [`Self::reserve`] before `done`; it is consumed
    /// exactly once when the reserving slot publishes Pending.
    fn done(&self, token: Token, outcome: Outcome) -> Result<(), Error>;

    /// Open any Resource, own or not, as this Module.
    ///
    /// # Errors
    /// As `Op::Open`.
    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error>;

    /// Any caller op on handles from `open`, as this Module.
    fn submit(&self, op: Op) -> Reply<Out>;

    /// Ops that need nothing of each other, and the reply to each in their
    /// order. Over a link they can share one wait; here each is submitted
    /// after the last.
    ///
    /// ```
    /// # use reovim_kernel_interface::{Calls, Op, Out, Rd, Reply};
    /// fn name_and_parent(ctx: &dyn Calls, rd: Rd) -> Vec<Reply<Out>> {
    ///     ctx.together(vec![Op::Info { rd }, Op::Parent { rd }])
    /// }
    /// ```
    fn together(&self, ops: Vec<Op>) -> Vec<Reply<Out>> {
        ops.into_iter().map(|op| self.submit(op)).collect()
    }
}

/// A unit of loading: one `start`, one `stop`, zero or more Drivers.
pub trait Module {
    /// Called once after load. `home` is `/module/<name>`.
    ///
    /// # Errors
    /// Any; the Kernel reports it from `load`.
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error>;

    /// Called before unload. Nothing is served after it.
    fn stop(&self) {}
}

/// A Module built and ready for `load`: the Module and its Drivers in
/// `DriverId` order. What a module crate's `boot` returns, so the binary
/// that links it names nothing else.
pub struct Booted {
    /// The Module, started by `load`.
    pub module: Rc<dyn Module>,
    /// Its Drivers; `drivers[i]` is `DriverId(i)`.
    pub drivers: Vec<Rc<dyn Driver>>,
}
