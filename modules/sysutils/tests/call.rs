//! Declared resource APIs replace the retired dynamic call command.
mod common;
use common::{line, text};
use reovim_rig::Rig;

#[test]
fn source_backed_open_save_new_and_refusals() {
    let rig = Rig::new("resource-calls");
    rig.file("note", b"hi\n");
    let host = common::host(&rig);
    let ctx = &host.own();
    let open = concat!(
        "text.open.open (text.open.at /module/text/open) ",
        "(resource /module/fs/root/note)"
    );
    text(ctx, "use text.open\nuse text.publish");
    text(ctx, &format!("opened = {open}"));
    let source = common::at(ctx, "/module/fs/root/note");
    let path = format!("/module/text/{}", source.0);
    let buffer = common::at(ctx, &path);
    text(ctx, &format!("opened = {open}"));
    assert_eq!(common::at(ctx, &path), buffer);
    text(ctx, &format!("text.publish.save (text.publish.at {path})"));
    assert_eq!(rig.disk("note"), b"hi\n");
    text(ctx, "first = text.open.new (text.open.at /module/text/open)");
    text(ctx, "second = text.open.new (text.open.at /module/text/open)");
    assert_ne!(
        common::at(ctx, "/module/text/new1"),
        common::at(ctx, "/module/text/new2")
    );
    assert_eq!(
        line(ctx, "text.publish.save (text.publish.at /module/text/missing)")
            .tier,
        2
    );
    let wrong = line(ctx, "text.open.open 1 2");
    assert_eq!(wrong.tier, 2);
    assert_ne!(wrong.diagnostics, "");
    assert_eq!(line(ctx, "text.open.nothing 1").tier, 2);
    assert_eq!(line(ctx, "resource /missing").tier, 2);
    text(ctx, "\"new\" | put /module/fs/root/made");
    assert_eq!(rig.disk("made"), b"new");
}
