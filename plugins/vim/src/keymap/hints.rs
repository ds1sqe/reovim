//! The next key at the resolver's current depth.

use super::{Binding, Key, Keymap, Mode};
use crate::Vim;
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use reovim_client_api::chrome::keymap::Hints;

impl Vim {
    pub(crate) fn can_show_keys(&self, count: usize) -> bool {
        self.mode == Mode::Normal
            && self.pending.operator.is_none()
            && self.pending.register.is_none()
            && count == 0
    }

    fn builtin_prefix(&self) -> Option<char> {
        self.pending.key.filter(|c| {
            matches!(c, 'g' | 'z') && self.can_show_keys(self.pending.count)
        })
    }

    /// Prefix, binding generation and immediate visibility for the host.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.enter_window_mode();
    /// assert!(vim.hint_state().2);
    /// ```
    #[must_use]
    pub fn hint_state(&self) -> (Vec<Key>, u64, bool) {
        let (mut prefix, revision) = self.binding_state();
        if let Some(c) = self.builtin_prefix() {
            prefix.push(Key::Char(c));
        }
        (prefix, revision, self.held.help || self.mode == Mode::Window)
    }

    /// Active continuations after leader expansion and conditional lookup.
    ///
    /// ```
    /// let vim = reovim_plugin_vim::Vim::default();
    /// assert!(vim.binding_hints(0).bindings.is_empty());
    /// ```
    #[must_use]
    pub fn binding_hints(&self, since: u64) -> Hints {
        if let Some(c) = self.builtin_prefix() {
            return builtin(c, since, self.is_paged());
        }
        let (keys, _) = self.binding_state();
        let mut hints = Hints {
            prefix: keys.iter().copied().map(label).collect(),
            since,
            bindings: Vec::new(),
        };
        if keys.is_empty() && !self.held.help {
            hints.since = 0;
            return hints;
        }
        if hints.prefix.len() > 4096 {
            hints.prefix.truncate(hints.prefix.floor_char_boundary(4093));
            hints.prefix.push_str("...");
        }
        hints.bindings = next_keys(&self.keymap, &keys);
        if self.mode != Mode::Normal {
            hints.bindings.retain(|b| b.line != "WindowMode");
        }
        if self.held.help {
            hints.since = 0;
            root_keys(&mut hints.bindings, self.recording().is_some());
        }
        hints
    }
}

fn root_keys(bindings: &mut Vec<Binding>, recording: bool) {
    if recording {
        bindings.retain(|b| b.keys != "q");
    }
    for (key, doc) in [("g", "go"), ("z", "view")] {
        if !bindings.iter().any(|b| b.keys == key) {
            bindings.push(row(key, doc));
        }
    }
}

fn label(key: Key) -> String {
    match key {
        Key::Char(' ') => "<Space>".into(),
        Key::Char('<') => "<lt>".into(),
        Key::Char(c) => String::from(c),
        Key::Ctrl(c) => format!("<C-{c}>"),
        Key::Alt(c) => format!("<M-{c}>"),
        Key::ShiftEnter => "<S-CR>".into(),
        Key::CtrlEnter => "<C-CR>".into(),
        Key::Enter => "<CR>".into(),
        Key::Backspace => "<BS>".into(),
        named => format!("<{named:?}>"),
    }
}

fn row(key: &str, doc: &str) -> Binding {
    Binding {
        keys: key.into(),
        line: String::new(),
        doc: doc.into(),
        enabled: true,
    }
}

fn next_keys(map: &Keymap, prefix: &[Key]) -> Vec<Binding> {
    let mut rows = Vec::new();
    let mut groups = BTreeMap::new();
    for binding in map.active() {
        let Some(read) = map.read(&binding.keys) else { continue };
        let Some(rest) = read.strip_prefix(prefix) else { continue };
        let Some(&key) = rest.first() else {
            rows.push(binding.clone());
            continue;
        };
        let group = groups.entry(label(key)).or_insert((None, 0));
        if rest.len() == 1 {
            group.0 = Some(binding);
        } else {
            group.1 += 1;
        }
    }
    let leader = map.read("<Leader>").unwrap_or_default();
    for (key, (exact, count)) in groups {
        let Some(exact) = exact else {
            let name = group_name(&leader, prefix, &key);
            let doc = name.map_or_else(|| format!("+{count}"), String::from);
            rows.push(row(&key, &doc));
            continue;
        };
        let mut binding = exact.clone();
        binding.keys = key;
        if binding.line == "WindowMode" && binding.doc == "Window mode" {
            binding.doc = "windows".into();
        }
        rows.push(binding);
    }
    rows
}

fn group_name(
    leader: &[Key],
    prefix: &[Key],
    key: &str,
) -> Option<&'static str> {
    if prefix.is_empty() {
        return match key {
            "]" => Some("next"),
            "[" => Some("prev"),
            _ if leader.first().copied().map(label).as_deref() == Some(key) => {
                Some("leader")
            }
            _ => None,
        };
    }
    match (prefix.strip_prefix(leader)?, key) {
        ([], "b") => Some("buffer"),
        ([], "c") => Some("code"),
        ([], "f") => Some("find"),
        ([], "g") => Some("git"),
        ([], "q") => Some("quit"),
        ([], "s") => Some("search"),
        ([], "t") => Some("toggles"),
        ([], "u") => Some("ui"),
        ([], "w") => Some("windows"),
        ([Key::Char('g')], "h") => Some("hunks"),
        _ => None,
    }
}

fn builtin(c: char, since: u64, paged: bool) -> Hints {
    let (heading, common, whole): (_, &[_], &[_]) = if c == 'g' {
        (
            "g go",
            &[
                ("?", "Show keys"),
                ("g", "First line"),
                ("j", "Screen line down"),
                ("k", "Screen line up"),
            ],
            &[
                ("e", "Previous word end"),
                ("E", "Previous WORD end"),
                ("u", "Lowercase"),
                ("U", "Uppercase"),
                ("~", "Toggle case"),
                ("v", "Reselect"),
                ("F", "Open file under cursor"),
                ("d", "Go to position"),
                ("t", "Next tab"),
                ("T", "Previous tab"),
            ],
        )
    } else {
        (
            "z view",
            &[
                ("z", "Center cursor line"),
                ("t", "Cursor line at top"),
                ("b", "Cursor line at bottom"),
                ("l", "Scroll right"),
                ("h", "Scroll left"),
                ("s", "Cursor at left"),
                ("e", "Cursor at right"),
            ],
            &[
                ("c", "Close fold"),
                ("o", "Open fold"),
                ("a", "Toggle fold"),
                ("R", "Open all folds"),
                ("M", "Close all folds"),
                ("j", "Next fold"),
                ("k", "Previous fold"),
                ("v", "Reveal cursor"),
            ],
        )
    };
    let extra = if paged { &[][..] } else { whole };
    let bindings =
        common.iter().chain(extra).map(|&(k, d)| row(k, d)).collect();
    Hints { prefix: heading.into(), since, bindings }
}
