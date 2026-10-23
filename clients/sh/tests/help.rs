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
        "cat [targets]                   Read the files in order as bytes."
    );
    assert_eq!(
        typed(ctx, &mut shell, "help \"cat\""),
        "cat [targets]                   Read the files in order as bytes.\n"
    );
    assert_eq!(result(ctx, "help cat").tier, 2);
    typed(ctx, &mut shell, "cd /module/fs/root");
    assert_eq!(complete(ctx, &shell, "cat no").candidates, ["note"]);
    typed(ctx, &mut shell, "load -l \"math.fipe\"");
    assert_eq!(typed(ctx, &mut shell, "math.add 4"), "5\n");
    assert_eq!(complete(ctx, &shell, "math.a").candidates, ["math.add"]);
    assert!(typed(ctx, &mut shell, "help \"math.add\"").contains("Add one."));
}
