//! Why a call into the tree of a Client failed, in words.
//!
//! The error alone does not say it: `Busy` is a Client that gave no
//! answer, and `Invalid` is also a Client whose link is down.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use fipe::value::Value;
use reovim_kernel_interface::{Calls, Error};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, env, ops};

use crate::value::CallError;

/// The Kernel ends a read of a Client's tree after this long.
const LIMIT: u64 = 2_000_000_000;

/// The Client a call was given a path into, watched from before it.
pub struct Watched {
    /// `/session/<id>/client/<cid>`.
    home: String,
    id: String,
    began: Option<u64>,
}

/// The first path among `args` that leads into the tree of a Client.
pub fn watch(
    ctx: &dyn Calls,
    surface: &str,
    args: &[Value],
) -> Option<Watched> {
    let (home, id) = args.iter().find_map(|arg| match arg {
        Value::Text(path) => client(ctx, surface, path),
        Value::Seq(items) => items.iter().find_map(|item| match item {
            Value::Text(path) => client(ctx, surface, path),
            _ => None,
        }),
        _ => None,
    })?;
    Some(Watched { home, id, began: time(ctx) })
}

fn client(
    ctx: &dyn Calls,
    surface: &str,
    path: &str,
) -> Option<(String, String)> {
    let path = if path.starts_with('/') {
        path.into()
    } else {
        let home = cell::resolve(ctx, ROOT, surface).ok()?;
        format!("{}/{path}", env::get(ctx, home, "cwd").ok()??)
    };
    let mut names = Vec::new();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => drop(names.pop()),
            name => names.push(name),
        }
    }
    let ["session", session, "client", id, "self", ..] = names.as_slice()
    else {
        return None;
    };
    Some((format!("/session/{session}/client/{id}"), (*id).into()))
}

fn time(ctx: &dyn Calls) -> Option<u64> {
    let rd = cell::resolve(ctx, ROOT, "/sys/info/time").ok()?;
    let bytes = ops::bytes(ctx, rd).ok()?;
    core::str::from_utf8(&bytes).ok()?.parse().ok()
}

impl Watched {
    fn words(&self, ctx: &dyn Calls, error: &CallError) -> Option<String> {
        let id = &self.id;
        match error {
            CallError::Refused(Error::Busy) => {
                let spent = time(ctx)?.saturating_sub(self.began?);
                (spent >= LIMIT)
                    .then(|| format!("Busy: client {id} gave no answer in 2 s"))
            }
            CallError::Refused(
                Error::Invalid | Error::Gone | Error::Cancelled,
            ) => {
                let home = cell::resolve(ctx, ROOT, &self.home).ok()?;
                ops::lookup(ctx, home, "self")
                    .is_err()
                    .then(|| format!("the link of client {id} is down"))
            }
            _ => None,
        }
    }
}

/// `error` as a person reads it.
pub fn said(
    ctx: &dyn Calls,
    watched: Option<&Watched>,
    error: &CallError,
) -> String {
    watched
        .and_then(|watched| watched.words(ctx, error))
        .unwrap_or_else(|| error.to_string())
}
