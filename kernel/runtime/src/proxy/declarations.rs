//! Declaration loading continues what found the row: the one installation
//! that wants it, or every walk that does.

use alloc::boxed::Box;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Decl, Hash};

use super::{After, Handle, Rights, Then, Token};
use super::{Error, Info, Kernel, ModuleId, Op, Out, Outcome, Proxy, Rd};
use crate::table::DECLS;

pub(super) struct Installation {
    pub client: Rd,
    pub parent: Rd,
    pub info: Info,
    pub after: After,
    apis: Vec<Decl>,
}

impl Installation {
    pub(super) const fn new(
        client: Rd,
        parent: Rd,
        info: Info,
        after: After,
    ) -> Self {
        Self { client, parent, info, after, apis: Vec::new() }
    }
}

/// What a loaded declaration goes to.
enum Whose {
    Row(Installation),
    /// The walks that wait for its hash ([`super::State::loads`]).
    Walks,
}

pub(super) struct Loading {
    whose: Whose,
    hash: Hash,
    step: Step,
}

enum Step {
    Lookup,
    Open,
    Read { h: Handle, bytes: Vec<u8> },
    Close { result: Result<Decl, Error> },
}

pub(super) fn install(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut install: Installation,
) -> Result<(), Error> {
    if proxy.state.borrow().retired.contains(&install.client) {
        return completed(
            proxy,
            kernel,
            id,
            token,
            install.after,
            Err(Error::Gone),
        );
    }
    while let Some(hash) = install.info.apis.get(install.apis.len()).copied() {
        let known = kernel.state.borrow().decls.get(&hash).cloned();
        if let Some(known) = known {
            install.apis.push(known);
            continue;
        }
        ask(proxy, token, hash, Whose::Row(install));
        return Ok(());
    }
    let result = publish(proxy, kernel, id, &install);
    completed(proxy, kernel, id, token, install.after, result)
}

/// Ask for a declaration the walks named in [`super::State::loads`]
/// wait for.
pub(super) fn load(proxy: &Proxy, hash: Hash) {
    let token = proxy.state.borrow_mut().token();
    ask(proxy, token, hash, Whose::Walks);
}

fn ask(proxy: &Proxy, token: Token, hash: Hash, whose: Whose) {
    let name = alloc::format!("{:016x}", hash.0);
    let op = Op::Lookup { rd: DECLS, name };
    hold(proxy, token, op, Loading { whose, hash, step: Step::Lookup });
}

/// The row of one installation, with every declaration it reports.
fn publish(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    install: &Installation,
) -> Result<Rd, Error> {
    let After::Refresh { row: refreshed, stamp } = &install.after else {
        let Installation { client, parent, info, apis, .. } = install;
        return self::row(proxy, kernel, id, (*client, *parent), info, apis);
    };
    let (client, row) = (install.client, *refreshed);
    placeable(proxy, kernel, client, install.parent)?;
    renamed(proxy, &install.apis)?;
    let known = proxy.state.borrow().to_server.get(&client).copied();
    let known = known.ok_or(Error::Gone)?;
    if known != row || proxy.state.borrow().refresh.get(&row) != Some(stamp) {
        return Err(Error::Stale);
    }
    kernel.calls(id).report(row, install.info.flags, &install.apis)?;
    told(proxy, client, row, &install.apis);
    Ok(row)
}

/// The mirror row for the rd `client` under `parent`, made where there
/// is none.
pub(super) fn row(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    (client, parent): (Rd, Rd),
    info: &Info,
    apis: &[Decl],
) -> Result<Rd, Error> {
    placeable(proxy, kernel, client, parent)?;
    renamed(proxy, apis)?;
    let known = proxy.state.borrow().to_server.get(&client).copied();
    if let Some(row) = known {
        return Ok(row);
    }
    let row = super::row(&kernel.calls(id), parent, info, apis)?;
    told(proxy, client, row, apis);
    Ok(row)
}

fn placeable(
    proxy: &Proxy,
    kernel: &Kernel,
    client: Rd,
    parent: Rd,
) -> Result<(), Error> {
    let gone = proxy.state.borrow().retired.contains(&client)
        || !kernel.state.borrow().table.exists(parent);
    if gone { Err(Error::Gone) } else { Ok(()) }
}

fn told(proxy: &Proxy, client: Rd, row: Rd, apis: &[Decl]) {
    let mut state = proxy.state.borrow_mut();
    state.bind(client, row);
    for decl in apis {
        state.decls.insert(decl.hash(), decl.clone());
    }
}

/// One Client gives a name and version one meaning, as Modules do.
fn renamed(proxy: &Proxy, apis: &[Decl]) -> Result<(), Error> {
    let state = proxy.state.borrow();
    let other = |a: &Decl, b: &Decl| {
        a.api == b.api && a.ver == b.ver && a.hash() != b.hash()
    };
    let twice = |api| state.decls.values().any(|known| other(api, known));
    if apis.iter().any(twice) { Err(Error::Invalid) } else { Ok(()) }
}

pub(super) fn completed(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    after: After,
    result: Result<Rd, Error>,
) -> Result<(), Error> {
    match after {
        After::Returned(returned) => super::identities::installed(
            proxy, kernel, id, token, *returned, result,
        ),
        After::Refresh { row, stamp } => {
            let mut state = proxy.state.borrow_mut();
            if state.refresh.get(&row) == Some(&stamp) {
                state.refresh.remove(&row);
            }
            drop(state);
            if let Err(error) = result {
                warn(kernel, row, error);
            }
            Ok(())
        }
    }
}

pub(super) fn answered(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    loading: Loading,
    outcome: Outcome,
) -> Result<(), Error> {
    let Loading { whose, hash, step } = loading;
    if matches!(whose, Whose::Walks) {
        proxy.heard(kernel, id, hash);
    }
    match step {
        Step::Lookup => lookup(proxy, kernel, id, token, whose, hash, outcome),
        Step::Open => opened(proxy, kernel, id, token, whose, hash, outcome),
        Step::Read { h, bytes } => {
            read(proxy, token, whose, hash, h, bytes, outcome);
            Ok(())
        }
        Step::Close { result } => {
            let result = result.and_then(|decl| match outcome {
                Ok(Out::Unit) => Ok(decl),
                other => Err(super::errored(&other)),
            });
            loaded(proxy, kernel, id, token, whose, hash, result)
        }
    }
}

fn lookup(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    whose: Whose,
    hash: Hash,
    outcome: Outcome,
) -> Result<(), Error> {
    let rd = match outcome {
        Ok(Out::Rd(rd)) => rd,
        other => {
            let refused = Err(super::errored(&other));
            return loaded(proxy, kernel, id, token, whose, hash, refused);
        }
    };
    let op = Op::Open { rd, rights: Rights::READ };
    hold(proxy, token, op, Loading { whose, hash, step: Step::Open });
    Ok(())
}

fn opened(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    whose: Whose,
    hash: Hash,
    outcome: Outcome,
) -> Result<(), Error> {
    let h = match outcome {
        Ok(Out::Handle(h)) => h,
        other => {
            let refused = Err(super::errored(&other));
            return loaded(proxy, kernel, id, token, whose, hash, refused);
        }
    };
    let op = Op::Read {
        h,
        at: 0,
        len: u32::try_from(Decl::MAX_BYTES).unwrap_or(u32::MAX - 1) + 1,
    };
    let step = Step::Read { h, bytes: Vec::new() };
    hold(proxy, token, op, Loading { whose, hash, step });
    Ok(())
}

fn read(
    proxy: &Proxy,
    token: Token,
    whose: Whose,
    hash: Hash,
    h: Handle,
    mut bytes: Vec<u8>,
    outcome: Outcome,
) {
    let chunk = match outcome {
        Ok(Out::Bytes(chunk)) => chunk,
        other => {
            close(proxy, token, whose, hash, h, Err(super::errored(&other)));
            return;
        }
    };
    if chunk.len() > Decl::MAX_BYTES.saturating_sub(bytes.len()) {
        close(proxy, token, whose, hash, h, Err(Error::Invalid));
        return;
    }
    if chunk.is_empty() {
        close(proxy, token, whose, hash, h, parsed(&bytes, hash));
        return;
    }
    bytes.extend(chunk);
    let op = Op::Read {
        h,
        at: bytes.len() as u64,
        len: u32::try_from(Decl::MAX_BYTES).unwrap_or(u32::MAX - 1) + 1,
    };
    let step = Step::Read { h, bytes };
    hold(proxy, token, op, Loading { whose, hash, step });
}

fn parsed(bytes: &[u8], hash: Hash) -> Result<Decl, Error> {
    let decl = Decl::parse(bytes)?;
    if decl.hash() != hash || decl.canonical() != bytes {
        return Err(Error::Invalid);
    }
    Ok(decl)
}

fn close(
    proxy: &Proxy,
    token: Token,
    whose: Whose,
    hash: Hash,
    h: Handle,
    result: Result<Decl, Error>,
) {
    let loading = Loading { whose, hash, step: Step::Close { result } };
    hold(proxy, token, Op::Close { h }, loading);
}

fn loaded(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    whose: Whose,
    hash: Hash,
    result: Result<Decl, Error>,
) -> Result<(), Error> {
    let Whose::Row(mut install) = whose else {
        proxy.declared(kernel, id, hash, &result);
        return Ok(());
    };
    match result {
        Ok(decl) => {
            install.apis.push(decl);
            self::install(proxy, kernel, id, token, install)
        }
        Err(error) => {
            completed(proxy, kernel, id, token, install.after, Err(error))
        }
    }
}

fn hold(proxy: &Proxy, token: Token, op: Op, loading: Loading) {
    proxy.hold(token, op, Then::Declaration(Box::new(loading)));
}

fn warn(kernel: &Kernel, row: Rd, error: Error) {
    kernel.say(crate::log::WARN, || {
        alloc::format!("mirror rd={} refresh err={error:?}", row.0)
    });
}

pub(super) fn references(loading: &Loading, rd: Rd) -> bool {
    let Whose::Row(install) = &loading.whose else { return false };
    install.client == rd
        || matches!(&install.after, After::Returned(returned)
            if super::identities::references(returned, rd))
}

/// Whether the walks wait for this one, and not a caller.
pub(super) const fn shared(loading: &Loading) -> bool {
    matches!(loading.whose, Whose::Walks)
}
