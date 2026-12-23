//! Apis a line uses that no crate here links, found where they are served.
//!
//! `client.API` is an api of any Client, this one first; `NAME.API` is an
//! api of the module `NAME`. A session takes its declarations when it
//! begins, so one that has run a line learns no more.

use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use fipe::decl::Declarations;
use reovim_kernel_interface::{Calls, Decl, Error, Flags, Rd};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::exec::{self, Api};
use crate::{Fipe, Surface};

/// Most resources looked at under one Client or module.
const MOST: usize = 4096;

impl Fipe {
    /// The declarations a new session starts with.
    pub(crate) fn declared(&self) -> Result<Declarations, Error> {
        let mut held = self.declarations.borrow_mut();
        if let Some(declarations) = &*held {
            return Ok(declarations.clone());
        }
        let declarations = exec::declarations_observed(self.startup.get())?;
        Ok(held.insert(declarations).clone())
    }

    /// Learn what `text` uses and nothing here declares. A line for the
    /// person when the surface's session began too early to know it.
    pub(crate) fn learn(
        &self,
        ctx: &dyn Calls,
        surface: &Surface,
        text: &str,
    ) -> Option<String> {
        let late: Vec<_> = text
            .lines()
            .filter_map(used)
            .filter(|(home, api)| {
                (self.knows(home, api)
                    || self.publish(ctx, home, api).is_some())
                    && self.late(surface, home, api)
            })
            .collect();
        if late.is_empty() || self.renew(surface) {
            return None;
        }
        let words = "a session started now has it";
        let lines = late.iter().map(|(h, a)| format!("{h}.{a}: {words}\n"));
        Some(lines.collect())
    }

    /// Whether `api` was found after the surface's session began.
    fn late(&self, surface: &Surface, home: &str, api: &str) -> bool {
        let holds = |apis: &[Api]| {
            apis.iter().any(|it| it.home == home && it.decl.api == api)
        };
        let executors = self.executors.borrow();
        let session = executors.get(surface).and_then(|s| s.executor.as_ref());
        holds(&self.published.borrow())
            && session.is_some_and(|executor| !holds(&executor.apis))
    }

    fn knows(&self, home: &str, api: &str) -> bool {
        self.declared().is_ok_and(|declared| {
            declared.get_module(&format!("{home}.{api}")).is_some()
                || declared
                    .get_module(home)
                    .is_some_and(|module| module.value(api).is_some())
        })
    }

    fn publish(&self, ctx: &dyn Calls, home: &str, api: &str) -> Option<()> {
        let decl = homes(ctx, home)
            .into_iter()
            .find_map(|root| served(ctx, root, api))?;
        let text = decl.render_in(home);
        self.declarations
            .borrow_mut()
            .as_mut()?
            .module(&format!("{home}.{api}"), &text)
            .ok()?;
        let api = Api { home: home.into(), decl, text };
        self.published.borrow_mut().push(api);
        Some(())
    }

    /// Let the next line begin a session, unless this one holds a line.
    fn renew(&self, surface: &Surface) -> bool {
        let mut executors = self.executors.borrow_mut();
        let holds = executors.get(surface).is_some_and(|session| {
            session
                .executor
                .as_ref()
                .is_none_or(|executor| executor.session.lines().count() > 1)
        });
        if !holds {
            executors.remove(surface);
        }
        !holds
    }
}

/// `home` and `api` of a line `use home.api` or `use home.api.name`.
fn used(line: &str) -> Option<(&str, &str)> {
    let name = line.trim_start().strip_prefix("use ")?.trim();
    let mut parts = name.split('.');
    let plain = |part: &&str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    Some((parts.next().filter(plain)?, parts.next().filter(plain)?))
}

fn homes(ctx: &dyn Calls, home: &str) -> Vec<Rd> {
    if home != "client" {
        let path = format!("/module/{home}");
        return cell::resolve(ctx, ROOT, &path).into_iter().collect();
    }
    let below = |rd| ops::children(ctx, rd).unwrap_or_default();
    let clients = cell::resolve(ctx, ROOT, "/session")
        .map(below)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|session| ops::lookup(ctx, session, "client").ok())
        .flat_map(below)
        .filter_map(|client| ops::lookup(ctx, client, "self").ok());
    cell::resolve(ctx, ROOT, "/self").into_iter().chain(clients).collect()
}

/// The declaration named `api` that something under `root` offers.
fn served(ctx: &dyn Calls, root: Rd, api: &str) -> Option<Decl> {
    let mut queue = VecDeque::from([root]);
    let mut seen = BTreeSet::new();
    let mut looked = 0;
    while let Some(rd) = queue.pop_front() {
        looked += 1;
        let Ok(info) = ops::info(ctx, rd) else { continue };
        let named = info
            .apis
            .iter()
            .filter(|hash| seen.insert(hash.0))
            .filter_map(|hash| ops::decl(ctx, *hash).ok())
            .find(|decl| decl.api == api);
        if named.is_some() {
            return named;
        }
        if looked + queue.len() < MOST && info.flags.contains(Flags::CONTAINER)
        {
            queue.extend(ops::children(ctx, rd).unwrap_or_default());
        }
    }
    None
}
