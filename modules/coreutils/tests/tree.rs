//! Semantic behavior through the declared line service.
mod common;
use common::{line, set, text};
use reovim_rig::Rig;

#[test]
fn drawing_order_depth_cwd_color_and_refusal() {
    let rig = Rig::new("tree-values");
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/deep", b"x");
    rig.file("one", b"x");
    rig.file("two", b"x");
    let host = common::host(&rig);
    let ctx = &host.own();
    set(ctx, "cwd", "/module/fs/root");
    assert_eq!(
        text(ctx, "tree"),
        concat!(
            "/module/fs/root\n├── sub\n│   └── deep\n",
            "├── one\n└── two\n\n1 containers, 3 cells\n"
        )
    );
    assert_eq!(
        text(ctx, "tree -L 1"),
        concat!(
            "/module/fs/root\n├── sub\n├── one\n└── two\n\n",
            "1 containers, 2 cells\n"
        )
    );
    assert_eq!(text(ctx, "tree one"), "one\n\n0 containers, 0 cells\n");
    set(ctx, "color", "true");
    assert!(text(ctx, "tree").contains("\x1b["));
    assert_eq!(line(ctx, "tree /missing").tier, 2);
}

#[test]
fn a_run_in_color_shows_the_control_characters_of_a_name() {
    let rig = Rig::new("tree-shown");
    std::fs::create_dir(rig.dir().join("d\x07")).unwrap();
    rig.file("d\x07/a\x1b]2;t\nb", b"");
    let host = common::host(&rig);
    let ctx = &host.own();
    set(ctx, "cwd", "/module/fs/root/d\x07");
    let end = "\n\n0 containers, 1 cells\n";
    let bytes = format!("/module/fs/root/d\x07\n└── a\x1b]2;t\nb{end}");
    assert_eq!(text(ctx, "tree"), bytes);
    set(ctx, "color", "true");
    let seen =
        format!("/module/fs/root/d^G\n└── \x1b[32ma^[]2;t^Jb\x1b[0m{end}");
    assert_eq!(text(ctx, "tree"), seen);
}

#[test]
fn deep_cwd_uses_resource_identity() {
    let rig = Rig::new("tree-deep-value");
    let names: Vec<_> = (0..64).map(|i| format!("d{i}")).collect();
    let deep = names.iter().fold(rig.dir().to_path_buf(), |p, n| p.join(n));
    std::fs::create_dir_all(deep).unwrap();
    let host = common::host(&rig);
    let ctx = &host.own();
    let path = format!("/module/fs/root/{}", names.join("/"));
    let rd = common::at(ctx, &path);
    set(ctx, "cwd", &format!("rd:{}", rd.0));
    assert_eq!(text(ctx, "pwd"), format!("rd:{}\n", rd.0));
    assert_eq!(
        text(ctx, "tree"),
        format!("rd:{}\n\n0 containers, 0 cells\n", rd.0)
    );
}
