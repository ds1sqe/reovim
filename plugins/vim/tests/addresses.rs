//! An address with a part that is none: nothing runs.

mod common;

use common::host::Host;
use reovim_plugin_vim::notation::keys;

fn type_in(host: &mut Host, line: &str) {
    for key in keys(line).unwrap() {
        host.typed(key);
    }
}

/// Not as Neovim, on purpose: see `addresses.md`. There `:d` and `:w` go
/// over the lines that were read, and `:%5d` empties the file.
#[test]
fn a_command_runs_on_no_part_of_an_address() {
    let text = "one\nb two\nthree\nb four\nfive\n";
    let mut host = Host::new(text);
    let unread = [
        ("%5", "5"),
        ("%+1", "+1"),
        ("%-", "-"),
        ("%%", "%"),
        ("%/b/", "/b/"),
        ("3.", "."),
        ("3%", "%"),
        ("2$", "$"),
        ("1,3$", "$"),
        ("1;2'a", "'a"),
    ];
    for (address, part) in unread {
        for command in ["d", "s/b/X/", "g/b/d", ""] {
            let line = format!(":{address}{command}<CR>");
            type_in(&mut host, &line);
            assert_eq!(host.vim.text(), text, "{line}");
            let refusal = format!("E488: Trailing characters: {part}");
            assert_eq!(host.vim.said(), refusal, "{line}");
        }
    }
}
