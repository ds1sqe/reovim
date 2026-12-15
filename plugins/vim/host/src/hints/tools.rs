//! The host handles tool keys before they reach the map.

use crate::{Editor, output::OutputKey};
use alloc::{string::String, vec::Vec};
use reovim_client_api::{
    Key, NONE, chrome::keymap::Binding, keyboard::Press, origin,
};
use reovim_kernel_interface::{Calls, Error};
use reovim_plugin_vim::keyed;

impl Editor {
    pub(super) fn tool_hints(
        &self,
        ctx: &dyn Calls,
        bindings: &mut Vec<Binding>,
    ) -> Result<(), Error> {
        for (key, label) in [
            (Key::Char('a'), "a"),
            (Key::Char('-'), "-"),
            (Key::Enter, "<CR>"),
            (Key::Esc, "<Esc>"),
            (Key::Char('q'), "q"),
            (Key::Char('x'), "x"),
            (Key::Up, "<Up>"),
            (Key::Down, "<Down>"),
        ] {
            let doc = self.tool_doc(ctx, key)?;
            Self::insert_hint(bindings, label, doc);
        }
        Ok(())
    }

    fn insert_hint(
        bindings: &mut Vec<Binding>,
        label: &str,
        doc: Option<&str>,
    ) {
        let Some(doc) = doc else { return };
        bindings.retain(|b| b.keys != label);
        bindings.push(Binding {
            keys: label.into(),
            line: String::new(),
            doc: doc.into(),
            enabled: true,
        });
    }

    fn tool_doc(
        &self,
        ctx: &dyn Calls,
        key: Key,
    ) -> Result<Option<&'static str>, Error> {
        let press = Press { key: 0, when: 0, source: NONE };
        let input = keyed(key, origin::TYPED, &press);
        if let Some(key) = self.directory_input(&input) {
            return Ok(Some(match key {
                Key::Enter => "Open entry",
                Key::Char('-') => "Parent directory",
                _ => "Create entry",
            }));
        }
        if let Some(action) = self.output_key(&input)? {
            return Ok(Some(match action {
                OutputKey::Close => "Close output",
                OutputKey::EditOption(_) => "Edit option",
                OutputKey::KeepOptions => "Keep options",
                OutputKey::RestoreOptions => "Restore options",
                OutputKey::TakeJump => "Go to position",
            }));
        }
        Ok(self.repl_key(ctx, &input)?.map(|_| match key {
            Key::Up => "Previous command",
            _ => "Next command",
        }))
    }
}
