//! `reovim server --log PATH`: every log entry in the file; without it
//! no file. Through real processes.

mod common;

use common::Server;

fn message(line: &str) -> &str {
    line.split_once(" kernel 6 ").unwrap().1
}

#[test]
fn the_log_file_holds_every_entry() {
    let server = Server::with("file", &[], true);
    let last = include_str!("../modules").lines().last().unwrap();
    let last = format!(" kernel 6 load module={last}\n");
    let first = server.logged(|text| text.contains(&last));
    let loaded: Vec<_> = first
        .lines()
        .filter_map(|line| {
            line.split_once(" kernel 6 load module=").map(|(_, name)| name)
        })
        .collect();
    let expected: Vec<_> = include_str!("../modules").lines().collect();
    assert_eq!(loaded, expected);
    assert!(first.starts_with("1 "), "{first}");
    // Each at its level: the Kernel's own are `info`, which is 6.
    assert!(first.contains(" kernel 6 load module=fs\n"), "{first}");
    // Writing the file is no session: nobody would answer for one.
    assert!(!first.contains("connect session="), "{first}");

    server.out(&["-c", "\"new\" | put /module/fs/root/made"]);
    assert_eq!(server.disk("made"), b"new");
    // The cli's link, from its connect to the disconnect its end
    // writes; the `call` pair the op made is measurement, kept at
    // `debug`, so it is not here.
    let text =
        server.logged(|text| text.contains(" kernel 6 disconnect session="));
    assert!(text.starts_with(&first), "{text}");
    let ended = text
        .lines()
        .find(|line| line.contains(" kernel 6 disconnect "))
        .unwrap();
    let link = ended.split_once(" kernel 6 disconnect ").unwrap().1;
    let events: Vec<_> = text[first.len()..].lines().map(message).collect();
    assert_eq!(
        events,
        [format!("connect {link}"), format!("disconnect {link}")]
    );
    assert!(!text.contains("call rd="), "{text}");

    // `cli log` includes the saved entries and its own new connection.
    let shown = server.out(&["log"]);
    assert!(shown.starts_with(&text), "{shown}");
    let extra: Vec<_> = shown[text.len()..].lines().map(message).collect();
    let [entry] = extra.as_slice() else { panic!("{shown}") };
    assert!(entry.starts_with("connect session="), "{shown}");
    let sequence = ended.split_whitespace().next().unwrap();
    let from = server.out(&["log", sequence]);
    assert!(from.starts_with(ended), "{from}");

    // The same run as `dmesg` reads it: what a link did, and nothing
    // of what it asked for.
    let said = server.out(&["dmesg", "-t", "-l", "info"]);
    assert!(said.starts_with("load module="), "{said}");
    assert!(said.contains("load module=fs\n"), "{said}");
    assert!(said.contains(&format!("disconnect {link}\n")), "{said}");
    assert!(!said.contains("call "), "{said}");
    assert!(!said.contains("op="), "{said}");
}

#[test]
fn without_the_option_no_file_is_touched() {
    let server = Server::start("none");
    server.out(&["stat", "/"]);
    assert!(!server.dir.join("log").exists());
}
