//! File parser hints come from the Client that tried to open the view.
//! An optional embedded grammar has no effect on the notification row.

use alloc::format;
use reovim_sdk::log::Entry;

use super::State;

const INJECTED: &str = "syntax: no usable injected parser for ";
const PINS: &str = include_str!("../../../modules/syntax/parsers.tsv");

impl State {
    pub(super) fn log_notice(&mut self, source: &str, entry: &Entry, now: u64) {
        let text = entry.text();
        let syntax = entry.level == 4 && entry.mark == "syntax";
        if syntax && text.starts_with("syntax.open: no usable parser for ") {
            return;
        }
        if syntax
            && let Some((name, _path)) =
                text.strip_prefix(INJECTED).and_then(|s| s.split_once(" at "))
        {
            self.missing_injection(name);
            return;
        }
        self.admit(source, entry.level, &text, now);
    }

    fn missing_injection(&mut self, name: &str) {
        if !self.missing_injections.insert(name.into()) {
            return;
        }
        let mut message = format!("{INJECTED}{name}");
        if PINS.lines().any(|row| row.split('\t').next() == Some(name)) {
            message.push_str(": scripts/syntax-install.sh ");
            message.push_str(name);
        }
        self.remember("syntax", 6, &message);
    }
}

#[test]
fn an_older_payload_keeps_its_warning_on_the_row_and_in_history() {
    let text = "syntax: no usable parser for rust at /parser/rust.so; \
                run scripts/syntax-install.sh rust";
    let entry = Entry {
        seq: 1,
        time: 0,
        mark: "syntax".into(),
        level: 4,
        bytes: text.as_bytes().into(),
    };
    let mut state = State::default();
    state.log_notice("/sys/log", &entry, 1);
    assert_eq!(state.visible, text);
    let expected = format!("/sys/log [warn] {text}\n");
    assert_eq!(state.history.back(), Some(&expected));
}
