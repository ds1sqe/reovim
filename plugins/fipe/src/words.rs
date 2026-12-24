//! Why a command failed, in words.
//!
//! The error alone does not say it: `Busy` is a Client that gave no
//! answer, `Invalid` is also a Client whose link is down or a name that
//! is missing, and what `cat` cannot print is a service or too large.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use fipe::value::Value;
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_sdk::walk::{ROOT, Step, walk};
use reovim_sdk::{cell, env, ops};

use crate::value::CallError;

/// The Kernel ends a read of a Client's tree after this long.
const LIMIT: u64 = 2_000_000_000;

/// A Client whose tree a path leads into.
#[derive(PartialEq, Eq)]
struct Client {
    /// `/session/<id>/client/<cid>`.
    home: String,
    id: String,
}

/// The Clients that `args` lead into, each once and in their order.
fn clients(ctx: &dyn Calls, surface: &str, args: &[Value]) -> Vec<Client> {
    let given = args.iter().flat_map(|arg| match arg {
        Value::Seq(items) => items.as_slice(),
        one => core::slice::from_ref(one),
    });
    let mut found = Vec::new();
    for value in given {
        let Value::Text(path) = value else { continue };
        let Some(client) = client(ctx, surface, path) else { continue };
        if !found.contains(&client) {
            found.push(client);
        }
    }
    found
}

fn client(ctx: &dyn Calls, surface: &str, path: &str) -> Option<Client> {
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
    let home = format!("/session/{session}/client/{id}");
    Some(Client { home, id: (*id).into() })
}

fn time(ctx: &dyn Calls) -> Option<u64> {
    let rd = cell::resolve(ctx, ROOT, "/sys/info/time").ok()?;
    let bytes = ops::bytes(ctx, rd).ok()?;
    core::str::from_utf8(&bytes).ok()?.parse().ok()
}

impl Client {
    /// Whether it gives no answer. The Kernel holds the names it has seen,
    /// so one that nothing has is asked for.
    fn silent(&self, ctx: &dyn Calls) -> bool {
        cell::resolve(ctx, ROOT, &format!("{}/self", self.home))
            .and_then(|tree| ops::lookup(ctx, tree, "?"))
            == Err(Error::Busy)
    }

    /// The words for it when it is there and its tree is not.
    fn down(&self, ctx: &dyn Calls) -> Option<String> {
        let home = cell::resolve(ctx, ROOT, &self.home).ok()?;
        ops::lookup(ctx, home, "self")
            .is_err()
            .then(|| format!("the link of client {} is down", self.id))
    }
}

/// One call of a command, for the words of its refusal.
pub struct Call<'a> {
    ctx: &'a dyn Calls,
    surface: &'a str,
    /// The owner and the name.
    command: (&'a str, &'a str),
    args: &'a [Value],
    clients: Vec<Client>,
    /// When it began, if it was given a path into a Client.
    began: Option<u64>,
}

impl<'a> Call<'a> {
    /// Before the call is made.
    pub fn new(
        ctx: &'a dyn Calls,
        surface: &'a str,
        command: (&'a str, &'a str),
        args: &'a [Value],
    ) -> Self {
        let clients = clients(ctx, surface, args);
        let began = if clients.is_empty() { None } else { time(ctx) };
        Self { ctx, surface, command, args, clients, began }
    }

    /// `error` as a person reads it.
    pub fn said(&self, error: &CallError) -> String {
        self.silent(error)
            .or_else(|| self.lost(error))
            .or_else(|| self.unread(error))
            .unwrap_or_else(|| error.to_string())
    }

    /// The Client that a call waited for in vain. The Kernel waits the
    /// limit out once, and refuses the calls after that at once.
    fn silent(&self, error: &CallError) -> Option<String> {
        let CallError::Refused(Error::Busy) = error else { return None };
        let spent = time(self.ctx)?.saturating_sub(self.began?);
        let silent = self.clients.iter().find(|one| one.silent(self.ctx));
        // It may run again by now.
        let waited = || self.clients.last().filter(|_| spent >= LIMIT);
        let id = &silent.or_else(waited)?.id;
        Some(format!("Busy: client {id} gave no answer in 2 s"))
    }

    /// The names in the tree that the command was given.
    fn paths(&self) -> Vec<&str> {
        let at = match self.command {
            ("coreutils", "cat" | "ls") => self.args.len().saturating_sub(1),
            ("coreutils", "grep_dir") => 1,
            ("coreutils", "stat" | "tree" | "put" | "append" | "pour")
            | (
                "sysutils",
                "capture" | "capture_follow" | "follow" | "keys" | "watch",
            )
            | ("cli", "cd" | "source")
            | ("sdk", "resource") => 0,
            // Only `load -l` of a script reads through the tree.
            ("client", "load") => match self.args {
                [Value::Record(local), Value::Text(path)]
                    if local.constructor == 0 && path.ends_with(".fipe") =>
                {
                    1
                }
                _ => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        let given = match self.args.get(at) {
            Some(Value::Seq(targets)) => targets.as_slice(),
            Some(target) => core::slice::from_ref(target),
            None => return Vec::new(),
        };
        let text = given.iter().filter_map(|target| match target {
            Value::Text(path) => Some(path.as_str()),
            _ => None,
        });
        text.collect()
    }

    /// The first of the names that is not there, or whose Client is not.
    fn lost(&self, error: &CallError) -> Option<String> {
        // Below a cell a Driver may answer `Unsupported`; the file system
        // answers `Gone`.
        let CallError::Refused(
            Error::Invalid
            | Error::Unsupported
            | Error::Gone
            | Error::Cancelled,
        ) = error
        else {
            return None;
        };
        let cwd = self.cwd();
        let mut paths = self.paths().into_iter();
        paths.find_map(|path| self.not_there(cwd, path)).or_else(|| {
            self.clients.iter().find_map(|client| client.down(self.ctx))
        })
    }

    fn not_there(&self, cwd: Option<Rd>, path: &str) -> Option<String> {
        let client = client(self.ctx, self.surface, path);
        if let Some(down) = client.and_then(|client| client.down(self.ctx)) {
            return Some(down);
        }
        absent(self.ctx, cwd?, path).then(|| format!("{path} is missing"))
    }

    /// Why `cat` could not print one of its targets.
    fn unread(&self, error: &CallError) -> Option<String> {
        let CallError::Refused(error) = error else { return None };
        if self.command != ("coreutils", "cat") {
            return None;
        }
        let mut paths = self.paths().into_iter();
        match error {
            Error::Unsupported => paths.find_map(|path| self.service(path)),
            Error::Closed => paths.find_map(|path| self.special(path)),
            Error::NoSpace => paths
                .find_map(|path| self.large(path))
                .or_else(|| Some(format!("more than {MOST} for one read"))),
            _ => None,
        }
    }

    fn cwd(&self) -> Option<Rd> {
        let home = cell::resolve(self.ctx, ROOT, self.surface).ok()?;
        let cwd = env::get(self.ctx, home, "cwd").ok()?;
        let cwd = cwd.unwrap_or_else(|| "/".into());
        cell::resolve(self.ctx, ROOT, &cwd).ok()
    }

    fn target(&self, path: &str) -> Option<Rd> {
        cell::resolve(self.ctx, self.cwd()?, path).ok()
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

    fn special(&self, path: &str) -> Option<String> {
        let rd = self.target(path)?;
        reovim_text_api::special(self.ctx, rd).then(|| {
            format!(
                "{path} is not a file, but a pipe, a socket, a device or a \
                 link to itself"
            )
        })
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

/// Whether nothing stands at `path`. A directory that cannot be listed
/// refuses every name in it, so nothing is known of that one.
fn absent(ctx: &dyn Calls, from: Rd, path: &str) -> bool {
    let mut stopped = None;
    let found = walk(from, path, |step| match step {
        Step::Child { rd, name } => {
            stopped = Some(rd);
            ops::lookup(ctx, rd, name)
        }
        Step::Parent { rd } => {
            stopped = None;
            ops::parent(ctx, rd)
        }
    });
    match (found, stopped) {
        (Ok(rd), _) => {
            matches!(ops::info(ctx, rd), Err(Error::Invalid | Error::Gone))
                || deleted(ctx, rd)
        }
        (Err(Error::Invalid | Error::Unsupported | Error::Gone), Some(at)) => {
            ops::children(ctx, at).is_ok()
        }
        _ => false,
    }
}

/// Whether `rd` is a file or a directory that is no longer on disk; its
/// name stays known. `inspect` makes a directory a file when a file stands
/// there now, and these words change nothing: a directory is read instead,
/// which is refused in another way while anything is there.
fn deleted(ctx: &dyn Calls, rd: Rd) -> bool {
    let Ok((api, inspect)) = ops::method(ctx, rd, "inspect") else {
        return false;
    };
    let container = ops::info(ctx, rd)
        .is_ok_and(|info| info.flags.contains(Flags::CONTAINER));
    if !container {
        let answer = ops::call(ctx, rd, api, &inspect, Vec::new());
        return answer == Err(Error::Gone);
    }
    let Ok(h) = ctx.open(rd, Rights::READ) else { return false };
    let read = ops::read(ctx, h, 0, 1);
    ops::shut(ctx, &[h]);
    read == Err(Error::Gone)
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
