//! The next key at the resolver's current depth.

use super::{Binding, Key, Keymap, Mode};
use crate::Vim;
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use reovim_client_api::chrome::keymap::Hints;

const NORMAL_GROUPS: [(&str, &str); 2] = [("g", "go"), ("z", "view")];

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
        let (keys, _, _) = self.hint_state();
        let mut hints = Hints {
            prefix: keys.iter().copied().map(label).collect(),
            since,
            bindings: Vec::new(),
        };
        if keys.is_empty() && !self.held.help {
            hints.since = 0;
            return hints;
        }
        let names = group_names(&self.keymap, &keys);
        hints.bindings = next_keys(&self.keymap, &keys, &names);
        let title = normal_group(&hints.prefix)
            .filter(|_| self.can_show_keys(self.pending.count));
        if let [Key::Char(c)] = keys.as_slice()
            && title.is_some()
            && self.keymap.releases_prefix(&keys)
        {
            add_builtin(&mut hints.bindings, *c, self.is_paged());
        }
        if let Some(name) = names.get("").copied().or(title) {
            hints.prefix.push(' ');
            hints.prefix.push_str(name);
        }
        if hints.prefix.len() > 4096 {
            hints.prefix.truncate(hints.prefix.floor_char_boundary(4093));
            hints.prefix.push_str("...");
        }
        if self.mode != Mode::Normal {
            hints.bindings.retain(|b| b.line != "WindowMode");
        }
        if self.held.help {
            hints.since = 0;
            root_keys(&mut hints.bindings, &names, self.recording().is_some());
        }
        hints
    }
}

fn root_keys(bindings: &mut Vec<Binding>, names: &Names, recording: bool) {
    if recording {
        bindings.retain(|b| b.keys != "q");
    }
    for (key, title) in NORMAL_GROUPS {
        if !bindings.iter().any(|b| b.keys == key) {
            let doc = names.get(key).copied().unwrap_or(title);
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
        Key::Delete => "<Del>".into(),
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

type Names<'a> = BTreeMap<String, &'a str>;

// The empty suffix names the held prefix itself.
fn group_names<'a>(map: &'a Keymap, prefix: &[Key]) -> Names<'a> {
    let mut names = Names::new();
    for entry in map.map.iter().filter(|e| e.group) {
        let Some(keys) = map.read(&entry.binding.keys) else { continue };
        let suffix = match keys.strip_prefix(prefix) {
            Some([]) => String::new(),
            Some([key]) => label(*key),
            _ => continue,
        };
        names.insert(suffix, entry.binding.doc.as_str());
    }
    names
}

fn next_keys(map: &Keymap, prefix: &[Key], names: &Names) -> Vec<Binding> {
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
            let name = group_name(names, &leader, prefix, &key);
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

fn normal_group(key: &str) -> Option<&'static str> {
    NORMAL_GROUPS.iter().find(|(k, _)| *k == key).map(|(_, doc)| *doc)
}

fn group_name<'a>(
    names: &Names<'a>,
    leader: &[Key],
    prefix: &[Key],
    key: &str,
) -> Option<&'a str> {
    if let Some(name) = names.get(key) {
        return Some(name);
    }
    if prefix.is_empty() {
        if let Some(name) = normal_group(key) {
            return Some(name);
        }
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
        ([Key::Char('t')], "r") => Some("copied reference"),
        _ => None,
    }
}

fn add_builtin(rows: &mut Vec<Binding>, c: char, paged: bool) {
    let (common, whole): (&[_], &[_]) = if c == 'g' {
        (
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
                ("J", "Join without spaces"),
                ("F", "Open file under cursor"),
                ("d", "Go to position"),
                ("t", "Next tab"),
                ("T", "Previous tab"),
            ],
        )
    } else {
        (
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
                ("C", "Close folds around"),
                ("O", "Open folds inside"),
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
    for &(key, doc) in common.iter().chain(extra) {
        if rows.len() < 4096 && !rows.iter().any(|b| b.keys == key) {
            rows.push(row(key, doc));
        }
    }
}
