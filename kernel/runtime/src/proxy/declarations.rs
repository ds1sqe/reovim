//! Declaration loading continues the same pending walk that found the row.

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

pub(super) struct Loading {
    install: Installation,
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
        let name = alloc::format!("{:016x}", hash.0);
        let op = Op::Lookup { rd: DECLS, name };
        let loading = Loading { install, hash, step: Step::Lookup };
        hold(proxy, token, op, loading);
        return Ok(());
    }
    finish(proxy, kernel, id, token, install)
}

fn finish(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    install: Installation,
) -> Result<(), Error> {
    let result = publish(proxy, kernel, id, &install);
    completed(proxy, kernel, id, token, install.after, result)
}

fn publish(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    install: &Installation,
) -> Result<Rd, Error> {
    if proxy.state.borrow().retired.contains(&install.client)
        || !kernel.state.borrow().table.exists(install.parent)
    {
        return Err(Error::Gone);
    }
    renamed(proxy, &install.apis)?;
    let calls = kernel.calls(id);
    let known = proxy.state.borrow().to_server.get(&install.client).copied();
    let rd = match (known, &install.after) {
        (Some(rd), After::Refresh { row, stamp }) => {
            if rd != *row
                || proxy.state.borrow().refresh.get(row) != Some(stamp)
            {
                return Err(Error::Stale);
            }
            calls.report(rd, install.info.flags, &install.apis)?;
            rd
        }
        (None, After::Refresh { .. }) => return Err(Error::Gone),
        (Some(rd), _) => return Ok(rd),
        (None, _) => {
            super::row(&calls, install.parent, &install.info, &install.apis)?
        }
    };
    let mut state = proxy.state.borrow_mut();
    state.bind(install.client, rd);
    for decl in &install.apis {
        state.decls.insert(decl.hash(), decl.clone());
    }
    Ok(rd)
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
        After::Walk(walk) => match result {
            Ok(_) => proxy.walk(kernel, id, token, walk),
            Err(error) => kernel.calls(id).done(token, Err(error)),
        },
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
    let Loading { install, hash, step } = loading;
    match step {
        Step::Lookup => {
            lookup(proxy, kernel, id, token, install, hash, outcome)
        }
        Step::Open => opened(proxy, kernel, id, token, install, hash, outcome),
        Step::Read { h, bytes } => {
            read(proxy, token, install, hash, h, bytes, outcome);
            Ok(())
        }
        Step::Close { result } => {
            let result = result.and_then(|decl| match outcome {
                Ok(Out::Unit) => Ok(decl),
                other => Err(super::errored(&other)),
            });
            loaded(proxy, kernel, id, token, install, result)
        }
    }
}

fn lookup(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    install: Installation,
    hash: Hash,
    outcome: Outcome,
) -> Result<(), Error> {
    let rd = match outcome {
        Ok(Out::Rd(rd)) => rd,
        other => {
            return completed(
                proxy,
                kernel,
                id,
                token,
                install.after,
                Err(super::errored(&other)),
            );
        }
    };
    let op = Op::Open { rd, rights: Rights::READ };
    hold(proxy, token, op, Loading { install, hash, step: Step::Open });
    Ok(())
}

fn opened(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    install: Installation,
    hash: Hash,
    outcome: Outcome,
) -> Result<(), Error> {
    let h = match outcome {
        Ok(Out::Handle(h)) => h,
        other => {
            return completed(
                proxy,
                kernel,
                id,
                token,
                install.after,
                Err(super::errored(&other)),
            );
        }
    };
    let op = Op::Read {
        h,
        at: 0,
        len: u32::try_from(Decl::MAX_BYTES).unwrap_or(u32::MAX - 1) + 1,
    };
    let step = Step::Read { h, bytes: Vec::new() };
    hold(proxy, token, op, Loading { install, hash, step });
    Ok(())
}

fn read(
    proxy: &Proxy,
    token: Token,
    install: Installation,
    hash: Hash,
    h: Handle,
    mut bytes: Vec<u8>,
    outcome: Outcome,
) {
    let chunk = match outcome {
        Ok(Out::Bytes(chunk)) => chunk,
        other => {
            close(proxy, token, install, hash, h, Err(super::errored(&other)));
            return;
        }
    };
    if chunk.len() > Decl::MAX_BYTES.saturating_sub(bytes.len()) {
        close(proxy, token, install, hash, h, Err(Error::Invalid));
        return;
    }
    if chunk.is_empty() {
        close(proxy, token, install, hash, h, parsed(&bytes, hash));
        return;
    }
    bytes.extend(chunk);
    let op = Op::Read {
        h,
        at: bytes.len() as u64,
        len: u32::try_from(Decl::MAX_BYTES).unwrap_or(u32::MAX - 1) + 1,
    };
    let step = Step::Read { h, bytes };
    hold(proxy, token, op, Loading { install, hash, step });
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
    install: Installation,
    hash: Hash,
    h: Handle,
    result: Result<Decl, Error>,
) {
    let loading = Loading { install, hash, step: Step::Close { result } };
    hold(proxy, token, Op::Close { h }, loading);
}

fn loaded(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut install: Installation,
    result: Result<Decl, Error>,
) -> Result<(), Error> {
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
    loading.install.client == rd
        || matches!(&loading.install.after, After::Returned(returned)
            if super::identities::references(returned, rd))
}
