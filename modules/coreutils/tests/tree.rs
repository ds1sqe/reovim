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
