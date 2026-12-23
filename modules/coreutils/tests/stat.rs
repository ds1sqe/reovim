//! Semantic behavior through the declared line service.
mod common;
use common::{line, set, text};
use reovim_rig::Rig;

#[test]
fn identity_dates_api_and_relative_refusal() {
    let rig = Rig::new("stat-values");
    rig.file("note", b"hi");
    let host = common::host(&rig);
    let ctx = &host.own();
    let source = text(ctx, "stat /module/text/open");
    let first = source.lines().next().unwrap();
    assert!(first.ends_with("  open,leaving,unsaved  open"), "{first}");
    let open = common::at(ctx, "/module/text/open");
    let info = reovim_sdk::ops::info(ctx, open).unwrap();
    assert_eq!(source.lines().nth(1).unwrap(), format!("rd {}", open.0));
    for (key, nanos) in
        [("ctime", info.ctime), ("mtime", info.mtime), ("atime", info.atime)]
    {
        let date = reovim_sdk::date::civil(nanos);
        let expected = format!(
            "{key} {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            date.year,
            date.month,
            date.day,
            date.hour,
            date.minute,
            date.second
        );
        assert!(source.lines().any(|line| line == expected), "{source}");
    }
    assert!(source.contains("open v2\n  0 open(Rd) -> Rd WRITE\n"));
    assert!(source.contains("  1 new() -> Rd WRITE\n"));
    let container = text(ctx, "stat /module/text");
    assert_eq!(container.lines().skip(5).collect::<String>(), "");
    set(ctx, "cwd", "/module");
    assert_eq!(text(ctx, "stat text/open"), source);
    assert_eq!(text(ctx, "stat ../module/./text/open"), source);
    set(ctx, "color", "true");
    assert!(text(ctx, "stat text/open").contains("\x1b["));
    assert_eq!(line(ctx, "stat /missing").tier, 2);
    let stat = text(ctx, "stat /bin/stat");
    assert!(stat.contains("  1 value("));
    assert!(!stat.contains("  0 run("));
}
