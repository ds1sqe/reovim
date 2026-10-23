//! The typed surface uses the language's declarations and one Session.
mod common;
use common::{host, result, typed};
use reovim_client_sh::Shell;
use reovim_rig::Rig;

#[test]
fn flags_positionals_and_environment_are_checked_by_fipe() {
    let rig = Rig::new("sh-declared-arguments");
    rig.file("note", b"hello");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    typed(ctx, &mut shell, "cd /module/fs/root");
    let long = typed(ctx, &mut shell, "ls -la");
    assert_eq!(long, typed(ctx, &mut shell, "ls -long -all"));
    assert_eq!(long, typed(ctx, &mut shell, "ls -l -a"));
    assert_eq!(long, typed(ctx, &mut shell, "ls --long --all"));
    let direct = typed(ctx, &mut shell, "stat note");
    assert_eq!(direct, typed(ctx, &mut shell, "stat -target note"));
    assert_eq!(typed(ctx, &mut shell, "cat note note"), "hellohello");
    for source in [
        "stat note note",
        "ls -color",
        "ls -screen",
        "tree -L",
        "tree -L \"x\"",
        "ls -- note",
    ] {
        let refused = result(ctx, source);
        assert_eq!(refused.tier, 2, "{source}: {refused:?}");
    }
    common::screen(ctx, 80, false).unwrap();
    assert_eq!(typed(ctx, &mut shell, "ls"), "note\n");
    let scoped = result(ctx, "with cwd /module { with screen 0 { ls } }");
    assert_eq!(scoped.tier, 0, "{scoped:?}");
    assert!(String::from_utf8(scoped.output).unwrap().contains("text\n"));
    assert_eq!(typed(ctx, &mut shell, "pwd"), "/module/fs/root\n");
}
