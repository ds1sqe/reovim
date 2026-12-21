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

use reovim_client_api::{chrome::keymap::Binding, notation};
use reovim_client_api::{origin::TYPED, resolver::Input};

use crate::{Effect, Key, Mode, Pending};

mod hints;
mod quit;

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
    pub(crate) help: bool,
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
    // Script order breaks ties after a Leader change.
    map: Vec<Entry>,
    facts: BTreeMap<String, String>,
    script: core::cell::OnceCell<String>,
    pub(crate) revision: u64,
    /// What `<Leader>` stands for, as typed.
    pub(crate) leader: String,
    pub(crate) timeout_ms: u32,
}

#[derive(Debug)]
struct Entry {
    group: bool,
    binding: Binding,
    conditions: Vec<(String, String)>,
}

impl Entry {
    fn applies(&self, facts: &BTreeMap<String, String>) -> bool {
        self.conditions
            .iter()
            .all(|(name, value)| facts.get(name) == Some(value))
    }

    fn same(&self, conditions: &[(String, String)]) -> bool {
        self.conditions.len() == conditions.len()
            && conditions.iter().all(|pair| self.conditions.contains(pair))
    }

    fn bytes(&self) -> usize {
        let b = &self.binding;
        12 + b.keys.len()
            + b.line.len()
            + b.doc.len()
            + self
                .conditions
                .iter()
                .map(|(k, v)| 6 + k.len() + v.len())
                .sum::<usize>()
    }
}

pub const DEFAULT_LEADER: &str = "<Space>";

pub const DEFAULT_TIMEOUT_MS: u32 = 1000;

impl Default for Keymap {
    /// Leader bindings follow the configured key, initially Space.
    fn default() -> Self {
        let map = alloc::vec![
            binding("<Leader>y", "point -yank", "Copy point to clipboard"),
            binding(
                "<Leader>Y",
                "point -yank -text",
                "Copy reference and text"
            ),
            binding("<Leader>w", "WindowMode", "Window mode"),
            // Legacy ESC x and Alt-x share bytes, so buffered Escape then x
            // can open the CLI. Even with extended Alt encoding, crossterm
            // folds raw ESC x into Alt. Separating them needs byte-level input
            // before crossterm, not a timeout after bytes have coalesced.
            binding("<M-x>", "cli", "Open CLI"),
        ];
        Self {
            map,
            facts: BTreeMap::new(),
            script: core::cell::OnceCell::new(),
            leader: String::from(DEFAULT_LEADER),
            revision: 0,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

fn read_keys(keys: &str, leader: &str) -> Option<Vec<Key>> {
    let spelled = keys.replace("<Leader>", leader);
    notation::keys(&spelled).filter(|keys| !keys.is_empty())
}

impl Keymap {
    fn deadline(&self, when: u64) -> u64 {
        when.saturating_add(u64::from(self.timeout_ms) * 1_000_000)
    }

    const fn in_time(&self, deadline: u64, when: u64, next: bool) -> bool {
        when < deadline || (self.timeout_ms == 0 && next)
    }

    /// The keys KEYS spells, every `<Leader>` standing for the leader
    /// as it is now. `None` for a spelling the notation does not read
    /// and for one that spells no key at all.
    pub(crate) fn read(&self, keys: &str) -> Option<Vec<Key>> {
        read_keys(keys, &self.leader)
    }

    /// What the map makes of `keys`, every KEYS read at this call:
    /// that is what "the leader is read at the key" costs, and a
    /// keymap is small.
    ///
    /// Among equally specific matches the last script line wins.
    pub(crate) fn fact(&self, keys: &[Key]) -> Fact {
        resolve(self.applicable(), keys)
    }

    // When a prefix fails, run the longest bound head and give back
    // everything else as native keys, including the mismatch.
    pub(super) fn bound_head(&self, keys: &[Key]) -> Option<(usize, String)> {
        let bound = |end| match self.fact(&keys[..end]) {
            Fact::Exact(line) | Fact::Longer(line) => Some((end, line)),
            Fact::Prefix | Fact::None => None,
        };
        (1..keys.len()).rev().find_map(bound)
    }

    // On mismatch an exact binding consumes the prefix. Only an unbound
    // prefix is released to Vim together with the next key.
    fn releases_prefix(&self, keys: &[Key]) -> bool {
        matches!(self.fact(keys), Fact::None | Fact::Prefix)
    }

    fn applicable(&self) -> impl Iterator<Item = (&Entry, Vec<Key>)> {
        self.map
            .iter()
            .filter(|e| !e.group && e.applies(&self.facts))
            .filter_map(|entry| Some((entry, self.read(&entry.binding.keys)?)))
    }

    // The picker and hints offer only the line the key would run.
    fn active(&self) -> Vec<&Binding> {
        let mut matches = BTreeMap::new();
        for (entry, read) in self.applicable() {
            let slot = matches.entry(crate::coded(&read)).or_insert(entry);
            *slot = winner(entry, slot);
        }
        let mut rows: Vec<_> = matches.values().map(|e| &e.binding).collect();
        rows.sort_unstable_by_key(|b| &b.keys);
        rows
    }

    pub(crate) fn put(
        &mut self,
        keys: &[Key],
        spelled: &str,
        line: &str,
        doc: &str,
        conditions: Vec<(String, String)>,
    ) -> bool {
        let mut next = binding(spelled, line, doc);
        next.conditions = conditions;
        self.install(keys, next, line.is_empty())
    }

    fn install(&mut self, keys: &[Key], next: Entry, remove: bool) -> bool {
        let (removed, bytes) = replacements(self, keys, &next);
        if remove && removed.is_empty() {
            return false;
        }
        if !remove
            && (self.map.len() - removed.len() >= 4096
                || bytes > 4 * 1024 * 1024)
        {
            return false;
        }
        for i in removed.into_iter().rev() {
            self.map.remove(i);
        }
        if !remove {
            self.map.push(next);
        }
        self.changed();
        true
    }

    pub(crate) fn changed(&mut self) {
        self.script.take();
        self.revision = self.revision.wrapping_add(1);
    }

    // The host compares the replay bytes on every frame. A change of
    // focus affects the matches but leaves the script intact.
    pub(crate) fn text(&self) -> String {
        self.script.get_or_init(|| script(self)).clone()
    }
}

fn replacements(
    map: &Keymap,
    keys: &[Key],
    next: &Entry,
) -> (Vec<usize>, usize) {
    let mut removed = Vec::new();
    let mut bytes = 4 + next.bytes();
    for (i, entry) in map.map.iter().enumerate() {
        if entry.group == next.group
            && entry.same(&next.conditions)
            && map.read(&entry.binding.keys).as_deref() == Some(keys)
        {
            removed.push(i);
        } else {
            bytes += entry.bytes();
        }
    }
    (removed, bytes)
}

/// Print in spelling order unless a Leader collision needs script
/// order to preserve the winner. Removed defaults remain absent.
fn script(map: &Keymap) -> String {
    let mut rows: Vec<_> = map.map.iter().collect();
    let mut seen = BTreeMap::new();
    if rows.iter().all(|e| {
        let spelling = &e.binding.keys;
        let Some(keys) = map.read(spelling) else { return true };
        seen.insert(crate::coded(&keys), spelling)
            .is_none_or(|previous| previous <= spelling)
    }) {
        rows.sort_by_key(|e| &e.binding.keys);
    }
    let mut out = String::new();
    for entry in rows {
        out.push_str("bind ");
        if entry.group {
            out.push_str(crate::bins::GROUP);
            out.push(' ');
            out.push_str(&entry.binding.keys);
            out.push(' ');
            quote(&mut out, &entry.binding.doc);
            out.push('\n');
            continue;
        }
        for (name, value) in &entry.conditions {
            out.push_str("-in ");
            out.push_str(name);
            out.push('=');
            out.push_str(value);
            out.push(' ');
        }
        out.push_str(&entry.binding.keys);
        out.push(' ');
        replay(&mut out, &entry.binding);
        out.push('\n');
    }
    out
}

const fn winner<'a>(candidate: &'a Entry, old: &'a Entry) -> &'a Entry {
    if candidate.conditions.len() >= old.conditions.len() {
        candidate
    } else {
        old
    }
}

fn resolve<'a>(
    entries: impl Iterator<Item = (&'a Entry, Vec<Key>)>,
    keys: &[Key],
) -> Fact {
    let mut exact: Option<&Entry> = None;
    let mut longer = false;
    for (entry, read) in entries {
        if read == keys {
            exact = Some(winner(entry, exact.unwrap_or(entry)));
        }
        longer |= read.len() > keys.len() && read.starts_with(keys);
    }
    match (exact.map(|e| e.binding.line.clone()), longer) {
        (Some(line), false) => Fact::Exact(line),
        (Some(line), true) => Fact::Longer(line),
        (None, true) => Fact::Prefix,
        (None, false) => Fact::None,
    }
}

pub fn conditions(condition: &str) -> Result<Vec<(String, String)>, &str> {
    let mut conditions = Vec::new();
    let mut names = alloc::collections::BTreeSet::new();
    for pair in condition.split_whitespace() {
        let Some((name, value)) = pair.split_once('=') else {
            return Err(pair);
        };
        if name.is_empty()
            || value.is_empty()
            || value.contains('=')
            || !names.insert(name)
        {
            return Err(pair);
        }
        conditions.push((String::from(name), String::from(value)));
    }
    Ok(conditions)
}

fn binding(keys: &str, line: &str, doc: &str) -> Entry {
    Entry {
        group: false,
        binding: Binding {
            enabled: true,
            keys: keys.into(),
            line: line.into(),
            doc: doc.into(),
        },
        conditions: Vec::new(),
    }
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
    /// Check a group spelling before executing any line of a script.
    /// Leader expands at execution, so use a valid stand-in here.
    ///
    /// ```
    /// use reovim_plugin_vim::Vim;
    /// assert!(Vim::valid_group_prefix("<Leader>n"));
    /// assert!(!Vim::valid_group_prefix("<BadKey>x"));
    /// ```
    #[must_use]
    pub fn valid_group_prefix(prefix: &str) -> bool {
        prefix.len() <= 64
            && !prefix.contains(char::is_whitespace)
            && read_keys(prefix, DEFAULT_LEADER).is_some()
    }

    /// Name an active key group, or clear its name with an empty string.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.name_group("<Leader>n", "notes");
    /// assert!(vim.bindings().contains(r#"bind -group <Leader>n "notes""#));
    /// ```
    pub fn name_group(&mut self, prefix: &str, name: &str) -> crate::Effect {
        if !Self::valid_group_prefix(prefix) {
            return self.refused(prefix);
        }
        let Some(keys) = self.keymap.read(prefix) else {
            return self.refused(prefix);
        };
        if name.len() > 256 || name.contains(['\n', '\r']) {
            return self.refused(name);
        }
        let mut group = binding(prefix, "", name);
        group.group = true;
        if !self.keymap.install(&keys, group, name.is_empty())
            && !name.is_empty()
        {
            return self.error("E: keymap refused: NoSpace");
        }
        crate::Effect::Moved
    }

    /// Supply a fact from the focused window for resolution and hints.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_when("x", "quit", "", "place=side");
    /// assert!(!vim.key_bindings().any(|b| b.keys == "x"));
    /// vim.binding_fact("place", "side");
    /// assert!(vim.key_bindings().any(|b| b.keys == "x"));
    /// ```
    pub fn binding_fact(&mut self, name: &str, value: &str) {
        if self.keymap.facts.get(name).is_some_and(|v| v == value) {
            return;
        }
        self.keymap.facts.insert(name.into(), value.into());
        self.keymap.revision = self.keymap.revision.wrapping_add(1);
        self.refresh_held_binding();
    }

    /// Live key bindings in keymap order, including user replacements.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind("gx", "edit other");
    /// assert!(vim.key_bindings().any(|b| b.keys == "gx"
    ///     && b.line == "edit other"));
    /// ```
    pub fn key_bindings(&self) -> impl Iterator<Item = &Binding> {
        self.keymap.active().into_iter()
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
        Some(self.keymap.deadline(last.press.when))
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
        if self.keymap.in_time(deadline, when, next.is_some())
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

    /// The keymap at `key`, before anything else this key would do:
    /// `Some` where the map took it, `None` where the key is itself.
    ///
    /// `past` says the key is one a failed prefix let go, which is not
    /// looked up again — but for an Alt the map knows alone, which
    /// nvim runs wherever it arrives.
    ///
    /// Named for the key and not `bound` alone: `bound()` is already
    /// the last byte the cursor may take (motion.rs).
    pub(super) fn bound_key(&mut self, key: Key, past: bool) -> Option<Effect> {
        if self.repeat.replaying
            || !(matches!(self.mode, Mode::Normal | Mode::Visual(_))
                || matches!(self.mode, Mode::Insert | Mode::Replace)
                    && matches!(key, Key::ShiftEnter | Key::CtrlEnter))
            || self.pending.key.is_some()
            || self.pending.operator.is_some()
        {
            return None;
        }
        if key == Key::Char('q')
            && self.macros.recording.is_some()
            && self.held.keys.is_empty()
        {
            return None;
        }
        let alone = self.held.keys.is_empty()
            && matches!(key, Key::Alt(_))
            && self.keymap.fact(&[key]) != Fact::None;
        let counted = self.pending.count > 0 || self.pending.register.is_some();
        if !alone && (past || counted) {
            return None;
        }
        if counted {
            // nvim runs a mapped Alt behind a count and behind a
            // register alike, and neither reaches the line.
            self.pending = Pending::default();
        }
        self.hold()
    }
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
            keymap.map.push(binding(keys, line, ""));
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
            keymap.map.push(binding(&keys, "line", ""));
        }
        let fresh = keys("fresh").unwrap();
        assert!(!keymap.put(&fresh, "fresh", "new", "", Vec::new()));
        assert_eq!(keymap.fact(&fresh), Fact::None);
        let keep = keys("keep").unwrap();
        assert_eq!(keymap.fact(&keep), Fact::Exact("original".into()));
        assert!(keymap.put(
            &keep,
            "keep",
            "replacement",
            "description",
            Vec::new()
        ));
        assert_eq!(keymap.fact(&keep), Fact::Exact("replacement".into()));
    }

    #[test]
    fn byte_limit_refuses_without_losing_prior_bindings() {
        let mut keymap = map(&[("keep", "original")]);
        let line = "x".repeat(4096);
        let refused = (0..2048)
            .map(|n| alloc::format!("b{n}"))
            .find(|spelled| {
                !keymap.put(
                    &keys(spelled).unwrap(),
                    spelled,
                    &line,
                    "",
                    Vec::new(),
                )
            })
            .expect("the encoded byte bound is enforced");
        assert_eq!(keymap.fact(&keys(&refused).unwrap()), Fact::None);
        assert_eq!(
            keymap.fact(&keys("keep").unwrap()),
            Fact::Exact("original".into())
        );
    }
}
