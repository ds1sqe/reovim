//! Semantic behavior through the declared line service.
mod common;
use common::{line, set, text};
use reovim_rig::Rig;

#[test]
fn layout_flags_color_and_relative_targets() {
    let rig = Rig::new("ls-values");
    for name in ["gamma", "alpha", "beta"] {
        rig.file(name, b"");
    }
    std::fs::create_dir(rig.dir().join("empty")).unwrap();
    let host = common::host(&rig);
    let ctx = &host.own();
    set(ctx, "cwd", "/module/fs/root");
    for (width, expected) in [
        ("0", "alpha\nbeta\nempty\ngamma\n"),
        ("80", "alpha  beta  empty  gamma\n"),
        ("14", "alpha  empty\nbeta   gamma\n"),
    ] {
        set(ctx, "screen", width);
        assert_eq!(text(ctx, "ls"), expected);
    }
    set(ctx, "screen", "0");
    assert_eq!(text(ctx, "ls empty"), "");
    assert_eq!(text(ctx, "ls ./alpha"), "alpha\n");
    assert_eq!(text(ctx, "ls .."), "root\n");
    let many = text(ctx, "ls empty alpha");
    assert_eq!(many, "empty:\n\nalpha:\nalpha\n");
    let long = text(ctx, "ls -la alpha");
    let rd = common::at(ctx, "/module/fs/root/alpha");
    assert!(long.starts_with(&format!("{} - rw  ", rd.0)));
    assert_eq!(text(ctx, "ls -a alpha"), format!("{} alpha\n", rd.0));
    assert!(long.ends_with("  alpha\n"));
    assert_eq!(long, text(ctx, "ls -l -a alpha"));
    set(ctx, "color", "true");
    assert!(text(ctx, "ls").contains("\x1b["));
    set(ctx, "screen", "20");
    let modules = text(ctx, "ls /module");
    assert_eq!(
        modules.lines().next().unwrap(),
        "\x1b[1;34mcoreutils\x1b[0m  \x1b[1;34msysutils\x1b[0m"
    );
    set(ctx, "screen", "0");
    assert!(text(ctx, "ls /module/text").contains("\x1b[32mopen\x1b[0m\n"));
    set(ctx, "color", "false");
    assert!(!text(ctx, "ls").contains("\x1b["));
    assert_eq!(line(ctx, "ls alpha /missing").tier, 2);
    assert_eq!(text(ctx, "ls | where container"), "empty\n");
}
