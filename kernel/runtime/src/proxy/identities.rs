//! Typed identities cross the same namespace boundary as resource walks.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Hash, Ty, value};

use super::declarations::{self, Installation};
use super::{After, Error, Kernel, ModuleId, Op, Out, Outcome, Proxy};
use super::{Rd, Reply, Then, Token};

/// The same path bound used by public resource path traversal.
const ANCESTRY: usize = 64;

pub(super) struct Returned {
    bytes: Vec<u8>,
    ty: Ty,
    todo: Vec<Rd>,
    path: Vec<Rd>,
    parent: Rd,
    current: Option<Rd>,
}

pub(super) fn input(
    proxy: &Proxy,
    ctx: &dyn Calls,
    api: Hash,
    method: u16,
    bytes: &[u8],
) -> Result<(Vec<u8>, Ty), Error> {
    let method = proxy
        .state
        .borrow()
        .decls
        .get(&api)
        .and_then(|decl| decl.method(method))
        .cloned()
        .ok_or(Error::Unsupported)?;
    let mut bytes = bytes.to_vec();
    value::map_rds(&mut bytes, &method.input, |rd| {
        let known = proxy.state.borrow().to_client.get(&rd).copied();
        if let Some(known) = known {
            return Ok(known);
        }
        match ctx.submit(Op::Info { rd }) {
            Reply::Ready(Ok(Out::Info(_))) => Ok(rd),
            _ => Err(Error::Gone),
        }
    })?;
    Ok((bytes, method.output))
}

pub(super) fn answered(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    ty: Ty,
    outcome: Outcome,
) -> Result<(), Error> {
    let mut bytes = match outcome {
        Ok(Out::Bytes(bytes)) => bytes,
        other => {
            return kernel.calls(id).done(token, Err(super::errored(&other)));
        }
    };
    let mut todo = BTreeSet::new();
    let result = value::map_rds(&mut bytes, &ty, |rd| {
        todo.insert(rd);
        Ok(rd)
    });
    if let Err(error) = result {
        return kernel.calls(id).done(token, Err(error));
    }
    let returned = Returned {
        bytes,
        ty,
        todo: todo.into_iter().collect(),
        path: Vec::new(),
        parent: Rd(0),
        current: None,
    };
    advance(proxy, kernel, id, token, returned)
}

fn mapped(proxy: &Proxy, kernel: &Kernel, client: Rd) -> Option<Rd> {
    let known = proxy.state.borrow().to_server.get(&client).copied();
    known.or_else(|| {
        kernel.state.borrow().table.exists(client).then_some(client)
    })
}

fn advance(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut returned: Returned,
) -> Result<(), Error> {
    while let Some(rd) = returned.todo.last().copied() {
        if proxy.state.borrow().retired.contains(&rd) {
            return kernel.calls(id).done(token, Err(Error::Gone));
        }
        if mapped(proxy, kernel, rd).is_some() {
            returned.todo.pop();
            continue;
        }
        returned.path.push(rd);
        proxy.hold(token, Op::Parent { rd }, Then::Parent(Box::new(returned)));
        return Ok(());
    }
    let result = value::map_rds(&mut returned.bytes, &returned.ty, |rd| {
        mapped(proxy, kernel, rd).ok_or(Error::Gone)
    });
    kernel.calls(id).done(token, result.map(|()| Out::Bytes(returned.bytes)))
}

pub(super) fn parented(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut returned: Returned,
    outcome: Outcome,
) -> Result<(), Error> {
    let parent = match outcome {
        Ok(Out::Rd(rd)) => rd,
        other => {
            return kernel.calls(id).done(token, Err(super::errored(&other)));
        }
    };
    if returned.path.contains(&parent) {
        return kernel.calls(id).done(token, Err(Error::Invalid));
    }
    if let Some(parent) = mapped(proxy, kernel, parent) {
        returned.parent = parent;
        return descend(proxy, kernel, id, token, returned);
    }
    if returned.path.len() == ANCESTRY {
        return kernel.calls(id).done(token, Err(Error::NoSpace));
    }
    returned.path.push(parent);
    proxy.hold(
        token,
        Op::Parent { rd: parent },
        Then::Parent(Box::new(returned)),
    );
    Ok(())
}

fn descend(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut returned: Returned,
) -> Result<(), Error> {
    let Some(rd) = returned.path.pop() else {
        return advance(proxy, kernel, id, token, returned);
    };
    if proxy.state.borrow().retired.contains(&rd) {
        return kernel.calls(id).done(token, Err(Error::Gone));
    }
    returned.current = Some(rd);
    proxy.hold(token, Op::Info { rd }, Then::ResultInfo(Box::new(returned)));
    Ok(())
}

pub(super) fn shaped(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut returned: Returned,
    outcome: Outcome,
) -> Result<(), Error> {
    let info = match outcome {
        Ok(Out::Info(info)) => info,
        other => {
            return kernel.calls(id).done(token, Err(super::errored(&other)));
        }
    };
    let Some(client) = returned.current.take() else {
        return kernel.calls(id).done(token, Err(Error::Invalid));
    };
    let install = Installation::new(
        client,
        returned.parent,
        info,
        After::Returned(Box::new(returned)),
    );
    declarations::install(proxy, kernel, id, token, install)
}

pub(super) fn installed(
    proxy: &Proxy,
    kernel: &Kernel,
    id: ModuleId,
    token: Token,
    mut returned: Returned,
    result: Result<Rd, Error>,
) -> Result<(), Error> {
    match result {
        Ok(parent) => {
            returned.parent = parent;
            descend(proxy, kernel, id, token, returned)
        }
        Err(error) => kernel.calls(id).done(token, Err(error)),
    }
}

pub(super) fn references(returned: &Returned, rd: Rd) -> bool {
    returned.todo.contains(&rd)
        || returned.path.contains(&rd)
        || returned.current == Some(rd)
}
