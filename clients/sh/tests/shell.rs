//! The typed surface uses the language's declarations and one Session.
mod common;
use common::{host, result, typed};
use reovim_client_sh::Shell;
use reovim_rig::Rig;

#[test]
fn cwd_previous_directory_identity_and_prompt_share_the_surface() {
    let rig = Rig::new("sh-cwd");
    rig.file("note", b"hi\n");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    assert_eq!(result(ctx, "cd \"-\"").tier, 2);
    assert_eq!(typed(ctx, &mut shell, "pwd"), "/\n");
    for path in ["/module/fs/root", "../root/./", "/module/text/../fs/root"] {
        assert_eq!(typed(ctx, &mut shell, &format!("cd {path}")), "");
        assert_eq!(typed(ctx, &mut shell, "pwd"), "/module/fs/root\n");
        assert_eq!(typed(ctx, &mut shell, "cat note"), "hi\n");
    }
    typed(ctx, &mut shell, "cd /module/text");
    assert_eq!(typed(ctx, &mut shell, "cd \"-\""), "");
    assert_eq!(shell.prompt(), "/module/fs/root > ");
    assert_eq!(typed(ctx, &mut shell, "cd \"-\""), "");
    assert_eq!(shell.path(), "/module/text");
    assert_eq!(typed(ctx, &mut shell, "cd"), "");
    assert_eq!(typed(ctx, &mut shell, "pwd"), "/\n");
    for source in ["cd /module/fs/root/note", "cd /missing/path"] {
        assert_eq!(result(ctx, source).tier, 2);
        assert_eq!(typed(ctx, &mut shell, "pwd"), "/\n");
    }
    assert_eq!(result(ctx, "cd -").tier, 2);
    let rd = reovim_sdk::cell::resolve(
        ctx,
        reovim_sdk::walk::ROOT,
        "/module/fs/root",
    )
    .unwrap();
    assert_eq!(typed(ctx, &mut shell, &format!("cd \"rd:{}\"", rd.0)), "");
    assert_eq!(shell.cwd(), rd);
}

#[test]
fn refused_line_has_no_effect_and_builtin_values_can_be_written() {
    let rig = Rig::new("sh-refusal");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    for source in ["pwd 1", "cd /module 1", "load \"\"", "unknown /"] {
        assert_eq!(result(ctx, source).tier, 2, "{source}");
    }
    let compared = result(ctx, "pwd > /module/fs/root/out");
    assert_eq!(compared.tier, 0, "{compared:?}");
    assert!(matches!(compared.output.as_slice(), b"True\n" | b"False\n"));
    assert!(!rig.dir().join("out").exists());
    assert_eq!(typed(ctx, &mut shell, "pwd | put /module/fs/root/out"), "");
    assert_eq!(rig.disk("out"), b"/");
    for source in
        ["load -l /missing.rvm", "load /missing.rvm", "unload \"text\""]
    {
        assert_eq!(result(ctx, source).tier, 2);
    }
}
