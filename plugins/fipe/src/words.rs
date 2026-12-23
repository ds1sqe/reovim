//! Why a command failed, in words.
//!
//! The error alone does not say it: `Busy` is a Client that gave no
//! answer, `Invalid` is also a Client whose link is down, and what `cat`
//! cannot print is a service or too large.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use fipe::value::Value;
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, env, ops};

use crate::value::CallError;

/// The Kernel ends a read of a Client's tree after this long.
const LIMIT: u64 = 2_000_000_000;

/// The Client a call was given a path into, watched from before it.
struct Watched {
    /// `/session/<id>/client/<cid>`.
    home: String,
    id: String,
    began: Option<u64>,
}

/// The first path among `args` that leads into the tree of a Client.
fn watch(ctx: &dyn Calls, surface: &str, args: &[Value]) -> Option<Watched> {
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

/// One call of a command, for the words of its refusal.
pub struct Call<'a> {
    ctx: &'a dyn Calls,
    surface: &'a str,
    /// The owner and the name.
    command: (&'a str, &'a str),
    args: &'a [Value],
    watched: Option<Watched>,
}

impl<'a> Call<'a> {
    /// Before the call is made.
    pub fn new(
        ctx: &'a dyn Calls,
        surface: &'a str,
        command: (&'a str, &'a str),
        args: &'a [Value],
    ) -> Self {
        let watched = watch(ctx, surface, args);
        Self { ctx, surface, command, args, watched }
    }

    /// `error` as a person reads it.
    pub fn said(&self, error: &CallError) -> String {
        self.watched
            .as_ref()
            .and_then(|watched| watched.words(self.ctx, error))
            .or_else(|| self.unread(error))
            .unwrap_or_else(|| error.to_string())
    }

    /// Why `cat` could not print one of its targets.
    fn unread(&self, error: &CallError) -> Option<String> {
        let CallError::Refused(error) = error else { return None };
        if self.command != ("coreutils", "cat") {
            return None;
        }
        let Some(Value::Seq(targets)) = self.args.last() else { return None };
        let mut paths = targets.iter().filter_map(|target| match target {
            Value::Text(path) => Some(path.as_str()),
            _ => None,
        });
        match error {
            Error::Unsupported => paths.find_map(|path| self.service(path)),
            Error::NoSpace => paths
                .find_map(|path| self.large(path))
                .or_else(|| Some(format!("more than {MOST} for one read"))),
            _ => None,
        }
    }

    fn target(&self, path: &str) -> Option<Rd> {
        let home = cell::resolve(self.ctx, ROOT, self.surface).ok()?;
        let cwd = env::get(self.ctx, home, "cwd").ok()?;
        let cwd = cwd.unwrap_or_else(|| "/".into());
        let cwd = cell::resolve(self.ctx, ROOT, &cwd).ok()?;
        cell::resolve(self.ctx, cwd, path).ok()
    }

    fn service(&self, path: &str) -> Option<String> {
        let rd = self.target(path)?;
        let info = ops::info(self.ctx, rd).ok()?;
        if info.flags.contains(Flags::CONTAINER) {
            return None;
        }
        let decl = info.apis.into_iter().find_map(|hash| {
            let decl = ops::decl(self.ctx, hash).ok()?;
            (!decl.methods.is_empty()).then_some(decl)
        })?;
        Some(format!(
            "{path} is a service ({}), called and not read: stat {path:?}",
            decl.api
        ))
    }

    fn large(&self, path: &str) -> Option<String> {
        let h = self.ctx.open(self.target(path)?, Rights::READ).ok()?;
        let size = size(|at| {
            ops::read(self.ctx, h, at, 1).is_ok_and(|bytes| !bytes.is_empty())
        });
        ops::shut(self.ctx, &[h]);
        let size = size.filter(|size| *size > ONE_READ)?;
        Some(format!("{path} is {size} bytes, more than {MOST} for one read"))
    }
}

/// What `cat` answers at most, in bytes.
const ONE_READ: u64 = 1_048_576;
const MOST: &str = "1 MiB (1048576)";

/// How many bytes there are, when `there` says whether one stands at an
/// offset and more than [`ONE_READ`] do. `None` past any real file.
fn size(there: impl Fn(u64) -> bool) -> Option<u64> {
    let mut end = ONE_READ;
    while there(end) {
        end = end.checked_mul(2)?;
    }
    let mut last = end / 2;
    while end - last > 1 {
        let middle = last + (end - last) / 2;
        if there(middle) {
            last = middle;
        } else {
            end = middle;
        }
    }
    Some(end)
}
