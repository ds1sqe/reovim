//! The keymap: keys to a `:` line, the leader they may be spelled
//! with, and the keys a binding may still turn out to be.
//!
//! A binding is data: KEYS as a person types them, in the shared key
//! notation, and the `:` line they run. Nothing here reads a file or
//! a format, and nothing here runs anything; lib.rs asks what the map
//! makes of the keys held so far and does what the answer says.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::{
    chrome::keymap::{Binding, Hints},
    notation,
};
use reovim_client_api::{origin::TYPED, resolver::Input};

use crate::Key;

/// What the map makes of the keys held so far.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fact {
    /// They are a binding, and no longer binding begins with them.
    Exact(String),
    /// They are a binding, and a longer one begins with them too: the
    /// line waits for a continuation or the binding deadline.
    Longer(String),
    /// They are no binding, but a longer one begins with them.
    Prefix,
    /// No binding begins with them.
    None,
}

/// The keys a binding may still be, and the keys a failed prefix let
/// go again.
///
/// One stay's, as the bell is: a Buffer left with a prefix half typed
/// does not carry it to the next.
#[derive(Debug, Default)]
pub struct Held {
    /// The inputs held while the map may still answer for them, each
    /// the `Press` its key was taken with and whose key it is.
    pub(crate) keys: Vec<Input>,
    pub(crate) shorter: Option<String>,
    /// The inputs the map answered for none of, which the host's
    /// queue runs again. They keep the origin they were taken with,
    /// and leave here marked `released`, so the queue alone says both
    /// whose a key is and that a prefix let it go.
    pub(crate) released: Vec<Input>,
}

/// The bindings and the leader they may be spelled with.
///
/// `leader` lives here rather than with the search options because
/// those are `Copy` and a `String` cannot be a field of them; it is
/// still one option with one home and one writer, `set`.
#[derive(Debug)]
pub struct Keymap {
    /// KEYS as typed, to the `:` line they run.
    map: BTreeMap<String, Binding>,
    pub(crate) revision: u64,
    /// What `<Leader>` stands for, as typed.
    pub(crate) leader: String,
    pub(crate) timeout_ms: u32,
}

pub const DEFAULT_LEADER: &str = "<Space>";

pub const DEFAULT_TIMEOUT_MS: u32 = 1000;

impl Default for Keymap {
    /// Leader bindings follow the configured key, initially Space.
    fn default() -> Self {
        let mut map = BTreeMap::new();
        map.insert(
            String::from("<Leader>y"),
            binding("<Leader>y", "point -yank", "Copy point to clipboard"),
        );
        map.insert(
            String::from("<Leader>Y"),
            binding(
                "<Leader>Y",
                "point -yank -text",
                "Copy reference and text",
            ),
        );
        map.insert(
            String::from("<Leader>w"),
            binding("<Leader>w", "WindowMode", "Window mode"),
        );
        // Legacy ESC x and Alt-x share bytes, so buffered Escape then x
        // can open the CLI. Even with extended Alt encoding, crossterm
        // folds raw ESC x into Alt; separating them needs byte-level input
        // before crossterm, not a timeout after bytes have coalesced.
        map.insert(String::from("<M-x>"), binding("<M-x>", "cli", "Open CLI"));
        Self {
            map,
            leader: String::from(DEFAULT_LEADER),
            revision: 0,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

impl Keymap {
    /// The keys KEYS spells, every `<Leader>` standing for the leader
    /// as it is now. `None` for a spelling the notation does not read
    /// and for one that spells no key at all.
    pub(crate) fn read(&self, keys: &str) -> Option<Vec<Key>> {
        let spelled = keys.replace("<Leader>", &self.leader);
        notation::keys(&spelled).filter(|keys| !keys.is_empty())
    }

    /// What the map makes of `keys`, every KEYS read at this call:
    /// that is what "the leader is read at the key" costs, and a
    /// keymap is small.
    ///
    /// Two KEYS may read the same once the leader has moved, so the
    /// first in the map's order answers.
    pub(crate) fn fact(&self, keys: &[Key]) -> Fact {
        let mut exact: Option<&String> = None;
        let mut longer = false;
        for (bound, binding) in &self.map {
            let read = self.read(bound);
            let read = read.as_deref().unwrap_or_default();
            exact = exact.or_else(|| (read == keys).then_some(&binding.line));
            longer |= read.len() > keys.len() && read.starts_with(keys);
        }
        match (exact, longer) {
            (Some(line), false) => Fact::Exact(line.clone()),
            (Some(line), true) => Fact::Longer(line.clone()),
            (None, true) => Fact::Prefix,
            (None, false) => Fact::None,
        }
    }

    /// Every KEYS that reads the same as `keys`, taken away; true
    /// where there was one.
    pub(crate) fn unbind(&mut self, keys: &[Key]) -> bool {
        let gone: Vec<String> = self
            .map
            .keys()
            .filter(|bound| self.read(bound).as_deref() == Some(keys))
            .cloned()
            .collect();
        for bound in &gone {
            self.map.remove(bound);
        }
        if !gone.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
        !gone.is_empty()
    }

    /// KEYS put to `line`, whatever else read the same taken away.
    pub(crate) fn put(
        &mut self,
        keys: &[Key],
        spelled: &str,
        line: &str,
        doc: &str,
    ) -> bool {
        let kept = self
            .map
            .iter()
            .filter(|(bound, _)| self.read(bound).as_deref() != Some(keys));
        let (count, bytes) = kept.fold(
            (1, 4 + 12 + spelled.len() + line.len() + doc.len()),
            |(count, bytes), (_, binding)| {
                (
                    count + 1,
                    bytes
                        + 12
                        + binding.keys.len()
                        + binding.line.len()
                        + binding.doc.len(),
                )
            },
        );
        if count > 4096 || bytes > 4 * 1024 * 1024 {
            return false;
        }
        self.unbind(keys);
        self.map.insert(spelled.into(), binding(spelled, line, doc));
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// What `/self/vim/keymap` reads: a line `bind KEYS LINE` a
    /// binding, in the map's order. It is a script that makes the
    /// bindings it lists and no more, so an unbound default is no
    /// line of it.
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for (keys, binding) in &self.map {
            out.push_str("bind ");
            out.push_str(keys);
            out.push(' ');
            replay(&mut out, binding);
            out.push('\n');
        }
        out
    }
}

fn binding(keys: &str, line: &str, doc: &str) -> Binding {
    Binding { keys: keys.into(), line: line.into(), doc: doc.into() }
}

fn replay(out: &mut String, binding: &Binding) {
    if binding.doc.is_empty() {
        out.push_str(&binding.line);
        return;
    }
    quote(out, &binding.line);
    out.push(' ');
    quote(out, &binding.doc);
}

fn quote(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl crate::Vim {
    /// Live key bindings in keymap order, including user replacements.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind("gx", "edit other");
    /// assert!(vim.key_bindings().any(|b| b.keys == "gx"
    ///     && b.line == "edit other"));
    /// ```
    pub fn key_bindings(&self) -> impl Iterator<Item = &Binding> {
        self.keymap.map.values()
    }

    /// Monotonic nanoseconds when the shorter typed binding becomes due.
    /// A pure prefix has no deadline. See [`Self::settle_binding`].
    ///
    /// ```
    /// let vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.binding_deadline(), None);
    /// ```
    #[must_use]
    pub fn binding_deadline(&self) -> Option<u64> {
        self.held.shorter.as_ref()?;
        let last = self.held.keys.last()?;
        Some(
            last.press
                .when
                .saturating_add(u64::from(self.keymap.timeout_ms) * 1_000_000),
        )
    }

    /// Resolve a waiting binding before consuming the next input. Pass
    /// its arrival time, or the host clock on an idle turn. A mismatch
    /// stays in the caller's queue so it can begin another mapping.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"plan\n");
    /// vim.bind("x", "set wrap");
    /// vim.bind("xx", "quit");
    /// let p = Press { key: 0, when: 100, source: NONE };
    /// vim.key(keyed(Key::Char('x'), origin::TYPED, &p));
    /// assert_eq!(vim.binding_deadline(), Some(1_000_000_100));
    /// assert!(vim.settle_binding(1_000_000_099, None).is_none());
    /// assert!(vim.settle_binding(1_000_000_100, None).is_some());
    /// assert_eq!(vim.binding_deadline(), None);
    /// ```
    pub fn settle_binding(
        &mut self,
        when: u64,
        next: Option<Key>,
    ) -> Option<crate::Effect> {
        let deadline = self.binding_deadline()?;
        if (when < deadline || (self.keymap.timeout_ms == 0 && next.is_some()))
            && self.continues_binding(next?)
        {
            return None;
        }
        self.finish_binding()
    }

    /// End a binding prefix on interruption, running its shorter mapping.
    /// Vim's modal prefixes and replayed keys have no timed binding.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.finish_binding(), None);
    /// ```
    pub fn finish_binding(&mut self) -> Option<crate::Effect> {
        self.held.keys.clear();
        let line = self.held.shorter.take()?;
        let effect = self.binding(&line);
        Some(self.absolute_effect(effect))
    }

    fn continues_binding(&self, next: Key) -> bool {
        let mut keys = self.binding_state().0;
        keys.push(next);
        self.keymap.fact(&keys) != Fact::None
    }

    pub(super) fn refresh_held_binding(&mut self) {
        if !self.held.keys.is_empty() {
            let keys = self.binding_state().0;
            self.arm_binding(self.keymap.fact(&keys));
        }
    }

    pub(super) fn arm_binding(&mut self, fact: Fact) {
        let typed = self.held.keys.iter().all(|input| input.origin == TYPED);
        self.held.shorter = match fact {
            Fact::Longer(line) if typed => Some(line),
            _ => None,
        };
    }

    /// Actual held keys and binding generation for event publication.
    #[must_use]
    pub fn binding_state(&self) -> (Vec<Key>, u64) {
        (
            self.held
                .keys
                .iter()
                .filter_map(|input| crate::key_of(&input.press))
                .collect(),
            self.keymap.revision,
        )
    }

    /// Continuations filtered with the resolver's actual Leader expansion.
    #[must_use]
    pub fn binding_hints(&self, since: u64) -> Hints {
        let (keys, _) = self.binding_state();
        if keys.is_empty() {
            return Hints {
                prefix: String::new(),
                since: 0,
                bindings: Vec::new(),
            };
        }
        let mut prefix = String::new();
        for key in &keys {
            let text = match key {
                Key::Char(' ') => String::from("<Space>"),
                Key::Char(c) => alloc::format!("{c}"),
                Key::Ctrl(c) => alloc::format!("<C-{c}>"),
                Key::Alt(c) => alloc::format!("<M-{c}>"),
                named => alloc::format!("<{named:?}>"),
            };
            prefix.push_str(&text);
        }
        if prefix.len() > 4096 {
            prefix.truncate(prefix.floor_char_boundary(4093));
            prefix.push_str("...");
        }
        let bindings = matching_hints(&self.keymap, &keys);
        Hints { prefix, since, bindings }
    }
}

fn matching_hints(keymap: &Keymap, keys: &[Key]) -> Vec<Binding> {
    let mut bindings = Vec::new();
    let mut exact = None;
    for binding in keymap.map.values() {
        let Some(read) = keymap.read(&binding.keys) else { continue };
        if read == keys {
            exact.get_or_insert(binding);
        } else if read.starts_with(keys) {
            bindings.push(binding.clone());
        }
    }
    if let Some(binding) = exact {
        bindings.insert(0, binding.clone());
    }
    bindings
}

#[cfg(test)]
mod tests {
    use super::*;

    use reovim_client_api::notation::keys;

    use reovim_client_api::origin::{FED, TYPED};

    use crate::{Effect, Key, Vim, tapped};

    /// A map of KEYS to a line each, under the default leader.
    fn map(bound: &[(&str, &str)]) -> Keymap {
        let mut keymap = Keymap::default();
        keymap.map.clear();
        for (keys, line) in bound {
            keymap.map.insert(String::from(*keys), binding(keys, line, ""));
        }
        keymap
    }

    #[test]
    fn the_four_facts() {
        let keymap =
            map(&[("\\w", "write"), ("\\wq", "wqall"), ("\\x", "xit")]);
        let fact = |text: &str| keymap.fact(&keys(text).unwrap());
        assert_eq!(fact("\\"), Fact::Prefix, "no binding, one begins here");
        assert_eq!(fact("\\w"), Fact::Longer(String::from("write")));
        assert_eq!(fact("\\x"), Fact::Exact(String::from("xit")));
        assert_eq!(fact("z"), Fact::None);
    }

    #[test]
    fn leader_is_read_at_the_call() {
        let mut keymap = map(&[("<Leader>w", "write")]);
        let write = Fact::Exact(String::from("write"));
        assert_eq!(keymap.fact(&keys("<Space>w").unwrap()), write);
        keymap.leader = String::from("\\");
        assert_eq!(keymap.fact(&keys("\\w").unwrap()), write);
        assert_eq!(keymap.fact(&keys("<Space>w").unwrap()), Fact::None);
    }

    #[test]
    fn leave_lets_go_of_a_half_held_prefix_and_keeps_the_keymap() {
        let mut vim = Vim::default();
        vim.loaded(b"abc\n");
        vim.bind("dx", "nohlsearch");
        let held = vim.key(tapped(Key::Char('d'), TYPED));
        assert_eq!(held, Effect::Nothing, "a prefix held");

        // The held keys are one stay's and go with it; the keymap is
        // kept, so the next `d` begins the prefix afresh rather than
        // the `x` finishing the one the stay before left half typed.
        vim.leave();
        assert_eq!(vim.keymap.fact(&keys("dx").unwrap()), xit());
        vim.key(tapped(Key::Char('x'), TYPED));
        assert_eq!(vim.text(), "bc\n", "`x` was itself");
    }

    /// `dx`'s line as `fact` answers for it.
    fn xit() -> Fact {
        Fact::Exact(String::from("nohlsearch"))
    }

    /// An `Alt` no binding knows is `<Esc>` then its char, let go as
    /// the key itself was taken: a macro's stay the macro's, so a
    /// bell drops them with the rest of its run.
    #[test]
    fn an_unbound_alt_lets_go_of_its_two_keys_as_the_run_s() {
        let mut vim = Vim::default();
        vim.loaded(b"abc\n");
        vim.key(tapped(Key::Alt('j'), FED));
        let origins: Vec<u64> =
            vim.held.released.iter().map(|input| input.origin).collect();
        assert_eq!(origins, [FED, FED]);
    }

    #[test]
    fn a_binding_of_the_same_keys_replaces() {
        let mut vim = Vim::default();
        vim.bind("<CR>", "write");
        vim.bind("<Enter>", "quit");
        let quit = Fact::Exact(String::from("quit"));
        assert_eq!(vim.keymap.fact(&keys("<CR>").unwrap()), quit);
        assert_eq!(
            vim.keymap.text(),
            concat!(
                "bind <Enter> quit\n",
                "bind <Leader>Y \"point -yank -text\" ",
                "\"Copy reference and text\"\n",
                "bind <Leader>w \"WindowMode\" \"Window mode\"\n",
                "bind <Leader>y \"point -yank\" \"Copy point to clipboard\"\n",
                "bind <M-x> \"cli\" \"Open CLI\"\n",
            ),
            "one binding of those keys, beside the default"
        );
    }

    #[test]
    fn entry_limit_preserves_the_map_and_allows_replacement() {
        let mut keymap = map(&[("keep", "original")]);
        for n in 0..4095 {
            let keys = alloc::format!("b{n}");
            keymap.map.insert(keys.clone(), binding(&keys, "line", ""));
        }
        let fresh = keys("fresh").unwrap();
        assert!(!keymap.put(&fresh, "fresh", "new", ""));
        assert_eq!(keymap.fact(&fresh), Fact::None);
        let keep = keys("keep").unwrap();
        assert_eq!(keymap.fact(&keep), Fact::Exact("original".into()));
        assert!(keymap.put(&keep, "keep", "replacement", "description"));
        assert_eq!(keymap.fact(&keep), Fact::Exact("replacement".into()));
    }

    #[test]
    fn byte_limit_refuses_without_losing_prior_bindings() {
        let mut keymap = map(&[("keep", "original")]);
        let line = "x".repeat(4096);
        let refused = (0..2048)
            .map(|n| alloc::format!("b{n}"))
            .find(|spelled| {
                !keymap.put(&keys(spelled).unwrap(), spelled, &line, "")
            })
            .expect("the encoded byte bound is enforced");
        assert_eq!(keymap.fact(&keys(&refused).unwrap()), Fact::None);
        assert_eq!(
            keymap.fact(&keys("keep").unwrap()),
            Fact::Exact("original".into())
        );
    }
}
