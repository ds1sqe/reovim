//! Typed hints observe the resolver; they never change held input.

mod tools;
mod windows;

use crate::{Editor, Mode};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::Key;
use reovim_client_api::chrome::keymap;
use reovim_kernel_interface::{Calls, Error, Kind, Rd};

#[derive(Default)]
pub struct Hints {
    state: (Vec<Key>, u64, bool),
    since: u64,
    dirty: bool,
}

const WINDOW_KIND: &str = "window.kind";

impl Editor {
    pub(super) fn check_facts(
        &self,
        ctx: &dyn Calls,
        conditions: &str,
    ) -> Result<(), Error> {
        let unknown = conditions
            .split_whitespace()
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, _)| name)
            .filter(|&name| name != WINDOW_KIND)
            .filter(|&name| self.unserved.borrow_mut().insert(name.into()));
        for name in unknown {
            let text = alloc::format!("bind: unserved fact {name}");
            self.messages.borrow().push(ctx, 4, &text)?;
        }
        Ok(())
    }

    pub(super) fn read_facts(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let window = self.stay()?.window;
        let kind = reovim_sdk::ops::lookup(ctx, window, "kind")?;
        let bytes = reovim_sdk::ops::bytes(ctx, kind)?;
        let value = core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
        self.vim.borrow_mut().binding_fact(WINDOW_KIND, value.trim_end());
        Ok(())
    }

    pub(super) fn observe_hints(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let state = self.vim.borrow().hint_state();
        let hints = self.hints.borrow();
        if state == hints.state {
            return Ok(());
        }
        let prefix_changed = state.0 != hints.state.0;
        drop(hints);
        let since = prefix_changed
            .then(|| began(ctx, state.0.is_empty()))
            .transpose()?;
        let mut hints = self.hints.borrow_mut();
        if let Some(since) = since {
            hints.since = since;
        }
        hints.state = state;
        hints.dirty = true;
        Ok(())
    }

    pub(super) fn publish_hints(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.observe_hints(ctx)?;
        if self.hints.borrow().dirty {
            ctx.changed(self.stay()?.cells.keymap, Kind::Modify)?;
            self.hints.borrow_mut().dirty = false;
        }
        Ok(())
    }
}

impl keymap::Api for Editor {
    fn current(&self, ctx: &dyn Calls, _: Rd) -> Result<keymap::Hints, Error> {
        self.read_facts(ctx)?;
        self.publish_hints(ctx)?;
        if self.vim.borrow().mode() == Mode::Window {
            return windows::current(ctx);
        }
        let since = self.hints.borrow().since;
        let mut hints = self.vim.borrow().binding_hints(since);
        if hints.prefix.is_empty() && self.hints.borrow().state.2 {
            self.tool_hints(ctx, &mut hints.bindings)?;
            hints.bindings.truncate(4096);
        }
        let needs_docs = hints.bindings.iter().any(|b| b.doc.is_empty());
        let commands = if needs_docs {
            crate::picking::metadata(ctx)?
        } else {
            Vec::new()
        };
        for binding in &mut hints.bindings {
            self.describe_binding(ctx, binding, &commands)?;
        }
        Ok(hints)
    }
}

impl Editor {
    fn describe_binding(
        &self,
        ctx: &dyn Calls,
        binding: &mut keymap::Binding,
        commands: &[reovim_client_api::exec::Command],
    ) -> Result<(), Error> {
        if binding.doc.is_empty() {
            let doc = description(commands, &binding.line);
            binding.doc = String::from(&doc[..doc.floor_char_boundary(256)]);
        }
        let Some(word) = toggle(&binding.line) else { return Ok(()) };
        let window = self.preview_origin()?.unwrap_or(self.stay()?.window);
        let spec = word.spec;
        let Ok(raw) = self.option_value(ctx, window, spec) else {
            return Ok(());
        };
        if let Ok(Some(next)) =
            crate::display_options::requested(ctx, word, &raw)
        {
            binding.doc = alloc::format!(
                "{}  {} → {}",
                spec.name,
                spec.display(&raw),
                spec.display(&next)
            );
        }
        Ok(())
    }
}

fn began(ctx: &dyn Calls, empty: bool) -> Result<u64, Error> {
    if empty {
        return Ok(0);
    }
    Ok(crate::clock_now(ctx)?.max(1))
}

fn description<'a>(
    commands: &'a [reovim_client_api::exec::Command],
    line: &'a str,
) -> &'a str {
    commands
        .iter()
        .find(|c| c.name == line)
        .and_then(|c| c.doc.lines().next())
        .filter(|s| !s.is_empty())
        .unwrap_or(line)
}

fn toggle(line: &str) -> Option<reovim_plugin_vim::options::Word<'_>> {
    use reovim_plugin_vim::{bins::canonical, ex_parts, options};
    let (range, name, bang, word) = ex_parts(line);
    if !range.is_empty() || bang || canonical(name) != "set" {
        return None;
    }
    let parsed = options::parse(word).ok()??;
    parsed.toggles().then_some(parsed)
}
