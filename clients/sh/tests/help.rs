//! The typed surface uses the language's declarations and one Session.
mod common;
use common::{host, result, typed};
use reovim_client_sh::Shell;
use reovim_rig::Rig;

#[test]
fn help_tab_flags_and_paths_come_from_declarations() {
    use reovim_client_sh::{complete, form};
    use reovim_sdk::{cell, walk::ROOT};
    let rig = Rig::new("sh-metadata");
    rig.file("note", b"hello");
    rig.file("math.fipe", b"## Add one.\npub add: I64 -> I64 = n => n + 1");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    shell.bind(ctx, cell::resolve(ctx, ROOT, "/self/term").unwrap()).unwrap();
    let help = typed(ctx, &mut shell, "help");
    for name in [
        "cat",
        "cd",
        "pwd",
        "help",
        "put",
        "append",
        "resource",
        "follow",
        "dmesg_follow",
        "capture_follow",
        "watch",
    ] {
        assert!(
            help.lines()
                .any(|line| line.split_whitespace().next() == Some(name)),
            "missing {name}: {help}"
        );
        assert!(complete(ctx, &shell, name).candidates.contains(&name.into()));
    }
    assert!(!complete(ctx, &shell, "call").candidates.contains(&"call".into()));
    assert!(
        complete(ctx, &shell, "ls -l").candidates.contains(&"-long".into())
    );
    assert_eq!(
        form(ctx, &shell, "cat").unwrap(),
        concat!(
            "cat [-raw] [targets]            Read the files in order; ",
            "-raw keeps a typed cell's bytes."
        )
    );
    assert_eq!(
        typed(ctx, &mut shell, "help \"cat\""),
        concat!(
            "cat [-raw] [targets]            Read the files in order; ",
            "-raw keeps a typed cell's bytes.\n"
        )
    );
    assert_eq!(result(ctx, "help cat").tier, 2);
    typed(ctx, &mut shell, "cd /module/fs/root");
    assert_eq!(complete(ctx, &shell, "cat no").candidates, ["note"]);
    typed(ctx, &mut shell, "load -l \"math.fipe\"");
    assert_eq!(typed(ctx, &mut shell, "math.add 4"), "5\n");
    assert_eq!(complete(ctx, &shell, "math.a").candidates, ["math.add"]);
    assert!(typed(ctx, &mut shell, "help \"math.add\"").contains("Add one."));
}

#[test]
fn every_command_has_help_and_a_wrong_name_is_said_in_words() {
    let rig = Rig::new("sh-help-names");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    let listing = typed(ctx, &mut shell, "help");
    let mut names = typed(ctx, &mut shell, "ls /self/bin /bin");
    names.retain(|c| c != ':');
    let commands =
        names.lines().filter(|name| !name.is_empty() && !name.starts_with('/'));
    let mut seen = 0;
    for name in commands {
        let said = typed(ctx, &mut shell, &format!("help {name:?}"));
        assert!(said.starts_with(name), "{name}: {said}");
        assert!(listing.contains(&said), "{name}: {said}");
        let form = said.find("  ").unwrap_or(0);
        assert!(form >= name.len(), "{name} has no gap: {said}");
        seen += 1;
    }
    assert!(seen > 15, "{names}");
    let wrong = result(ctx, "help \"nosuch\"").fault;
    let words = "no command is named \"nosuch\"; a name is quoted: help";
    assert!(wrong.contains(words), "{wrong}");
    assert!(!wrong.contains("[line"), "{wrong}");
    let bare = result(ctx, "help grep").diagnostics;
    let words = "grep here is the command, not its name: help \"grep\"";
    assert!(bare.contains(words), "{bare}");
}
