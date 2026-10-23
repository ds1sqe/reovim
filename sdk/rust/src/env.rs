//! Named text values, read from the nearest environment first.
//!
//! ```ignore
//! let value = reovim_sdk::env::get(ctx, home, "PATH")?;
//! ```

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{Calls, Error, Rd};

use crate::walk::ROOT;
use crate::{cell, declare, decode, encode, ops};

declare! {
    #[allow(clippy::module_inception, unused_imports)]
    /// Named text values; an empty value is still set.
    api env ver 1 {
        0 get(key: utf8(256)) -> Entry: READ;
        1 set(entry: Set) -> (): WRITE;
    }
    record Entry { set: bool, value: utf8(4096) }
    record Set { key: utf8(256), value: utf8(4096) }
}

pub use env::{Entry, Set};

/// The environment a write belongs to.
///
/// ```
/// use reovim_sdk::env::Level;
/// let level = Level::Client;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    /// The running Driver's home, for example `/self/cli`.
    Surface,
    /// The Client's `/self` directory.
    Client,
    /// The ancestor directly under `/session`, when present.
    Session,
}

/// Read `key` at `from`, then each parent through the root.
///
/// The running script's `with` is the nearest level.
/// Missing `env` children and children without this api are skipped.
/// An explicitly set empty string shadows every outer value.
///
/// ```ignore
/// assert_eq!(reovim_sdk::env::get(ctx, home, "missing")?, None);
/// ```
///
/// # Errors
/// Tree and provider failures are returned, including denied access.
pub fn get(
    ctx: &dyn Calls,
    from: Rd,
    key: &str,
) -> Result<Option<String>, Error> {
    if let Some(value) = scoped(ctx, key)? {
        return Ok(Some(value));
    }
    let mut at = from;
    loop {
        if let Some(value) = value(ctx, at, key)? {
            return Ok(Some(value));
        }
        if at == ROOT {
            return Ok(None);
        }
        at = ops::parent(ctx, at)?;
    }
}

/// Write at `level`, then record `env: <level> <key>=<value>` in the log.
///
/// ```ignore
/// reovim_sdk::env::set(ctx, home, Level::Client, "PATH", "/bin")?;
/// ```
///
/// # Errors
/// `Unsupported` when the level has no environment. Other tree, call
/// and log failures propagate; a log failure leaves the value set.
pub fn set(
    ctx: &dyn Calls,
    from: Rd,
    level: Level,
    key: &str,
    value: &str,
) -> Result<(), Error> {
    let (at, name) = match level {
        Level::Surface => (from, "surface"),
        Level::Client => (directory(ctx, "/self")?, "client"),
        Level::Session => (session(ctx, from)?, "session"),
    };
    let rd = offered(ctx, at)?.ok_or(Error::Unsupported)?;
    let entry = Set { key: key.into(), value: value.into() };
    ops::call(ctx, rd, env::hash(), &env::decl().methods[1], encode(&entry))?;
    let log = cell::resolve(ctx, ROOT, "/sys/log")?;
    ops::put(ctx, log, format!("env: {name} {key}={value}").into_bytes())?;
    Ok(())
}

/// A missing child is ordinary fallback; other failures remain visible.
fn offered(ctx: &dyn Calls, at: Rd) -> Result<Option<Rd>, Error> {
    let rd = match ops::lookup(ctx, at, "env") {
        Ok(rd) => rd,
        Err(Error::Invalid | Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(ops::info(ctx, rd)?.apis.contains(&env::hash()).then_some(rd))
}

/// The ancestor directly under `/session`; no provider is made here.
fn session(ctx: &dyn Calls, from: Rd) -> Result<Rd, Error> {
    let sessions = directory(ctx, "/session")?;
    let mut at = from;
    while at != ROOT {
        let parent = ops::parent(ctx, at)?;
        if parent == sessions {
            return Ok(at);
        }
        at = parent;
    }
    Err(Error::Unsupported)
}

/// Read one level without treating an empty string as an unset entry.
fn value(ctx: &dyn Calls, at: Rd, key: &str) -> Result<Option<String>, Error> {
    let Some(rd) = offered(ctx, at)? else { return Ok(None) };
    let method = &env::decl().methods[0];
    let out =
        ops::call(ctx, rd, env::hash(), method, encode(&String::from(key)))?;
    let entry: Entry = decode(&out)?;
    Ok(entry.set.then_some(entry.value))
}

/// An absent level is unsupported, just like an absent env child.
fn directory(ctx: &dyn Calls, path: &str) -> Result<Rd, Error> {
    match cell::resolve(ctx, ROOT, path) {
        Err(Error::Invalid | Error::Unsupported) => Err(Error::Unsupported),
        found => found,
    }
}

/// The Fipe service is optional; a provider failure is not a missing scope.
fn scoped(ctx: &dyn Calls, key: &str) -> Result<Option<String>, Error> {
    let rd = match cell::resolve(ctx, ROOT, "/self/fipe/scope") {
        Ok(rd) => rd,
        Err(Error::Invalid | Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error),
    };
    let out = ops::call(
        ctx,
        rd,
        env::hash(),
        &env::decl().methods[0],
        encode(&String::from(key)),
    )?;
    let entry: Entry = decode(&out)?;
    Ok(entry.set.then_some(entry.value))
}

/// A surface's text environment, shared by its env API calls.
///
/// ```
/// let values = reovim_sdk::env::Store::default();
/// assert!(!values.entry("cwd").set);
/// ```
#[derive(Debug, Default)]
pub struct Store(RefCell<BTreeMap<String, String>>);

impl Store {
    /// Read one local value, preserving an explicitly set empty string.
    ///
    /// ```
    /// assert!(!reovim_sdk::env::Store::default().entry("missing").set);
    /// ```
    #[must_use]
    pub fn entry(&self, key: &str) -> Entry {
        let values = self.0.borrow();
        let value = values.get(key);
        Entry {
            set: value.is_some(),
            value: value.cloned().unwrap_or_default(),
        }
    }

    /// Replace one local value.
    ///
    /// ```
    /// use reovim_sdk::env::{Store, Set};
    /// let values = Store::default();
    /// values.put(Set { key: "cwd".into(), value: "/".into() });
    /// assert_eq!(values.entry("cwd").value, "/");
    /// ```
    pub fn put(&self, entry: Set) {
        self.0.borrow_mut().insert(entry.key, entry.value);
    }
}

impl env::Api for Store {
    fn get(&self, _: &dyn Calls, _: Rd, key: String) -> Result<Entry, Error> {
        Ok(self.entry(&key))
    }

    fn set(&self, _: &dyn Calls, _: Rd, entry: Set) -> Result<(), Error> {
        self.put(entry);
        Ok(())
    }
}

/// A surface home offering only a map-backed env child.
///
/// ```
/// let surface = reovim_sdk::env::surface();
/// assert!(!surface.drivers.is_empty());
/// ```
#[must_use]
pub fn surface() -> reovim_kernel_interface::Booted {
    let values = Rc::new(Store::default());
    values.put(Set { key: "cwd".into(), value: "/".into() });
    reovim_kernel_interface::Booted {
        module: values.clone(),
        drivers: alloc::vec![values],
    }
}

impl reovim_kernel_interface::Module for Store {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        use reovim_kernel_interface::{DriverId, Flags};
        let rd = ctx.register(DriverId(0), home, Some("env"))?;
        ctx.report(rd, Flags::READ.union(Flags::WRITE), &[env::decl()])
    }
}

impl reovim_kernel_interface::Driver for Store {
    fn open(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: reovim_kernel_interface::Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        reovim_kernel_interface::Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        if api != env::hash() {
            return reovim_kernel_interface::Reply::err(Error::Unsupported);
        }
        env::dispatch(self, ctx, Rd(rd), method, input).into()
    }
}

/// Show the nearest value and each level visited by an environment walk.
/// The star marks the value used; missing entries remain visible.
///
/// ```ignore
/// let walk = reovim_sdk::env::trace(ctx, home, "cwd")?;
/// assert!(walk.contains("cwd"));
/// ```
///
/// # Errors
/// Tree and provider failures propagate just as for `get`.
pub fn trace(ctx: &dyn Calls, from: Rd, key: &str) -> Result<String, Error> {
    use core::fmt::Write as _;
    let mut text = String::new();
    let scoped = scoped(ctx, key)?;
    let mut selected = scoped.is_some();
    if let Some(value) = scoped {
        let _ = writeln!(text, "* with {key}={value}");
    }
    let mut at = from;
    loop {
        let entry = value(ctx, at, key)?;
        let mark = if !selected && entry.is_some() { "*" } else { " " };
        selected |= entry.is_some();
        let path = ops::where_is(ctx, at)?;
        let value = entry.as_deref().unwrap_or("<unset>");
        let _ = writeln!(text, "{mark} {path} {key}={value}");
        if at == ROOT {
            return Ok(text);
        }
        at = ops::parent(ctx, at)?;
    }
}
