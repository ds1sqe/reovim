//! Watch streams preserve event identity and release ownership on close.
mod common;
use common::{at, line, set};
use reovim_kernel_interface::Calls;
use reovim_rig::Rig;
use reovim_sdk::{cell::Open, encode, ops};

#[test]
fn events_color_refusals_and_cancellation() {
    for color in [false, true] {
        let rig = Rig::new(&format!("watch-values-{color}"));
        rig.file("note", b"hi");
        let host = common::host(&rig);
        let ctx = &host.own();
        set(ctx, "color", if color { "true" } else { "false" });
        let root = at(ctx, "/module/fs/root");
        ops::children(ctx, root).unwrap();
        let result = line(ctx, "watch /module/fs/root");
        assert_eq!(result.tier, 0, "{result:?}");
        let mut stream = Open::stream(ctx, result.stream).unwrap();
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        ops::call_by_name(ctx, root, "create", encode(&"made".to_string()))
            .unwrap();
        let (bytes, ended) = stream.more(ctx).unwrap();
        assert!(!ended);
        let shown = String::from_utf8(bytes).unwrap();
        let kind = if color { "\x1b[32mCreate\x1b[0m" } else { "Create" };
        assert!(shown.contains(&format!(" {kind} made\n")), "{shown}");
        assert!(!shown.contains("Attrib"), "{shown}");
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        let name = "a\x1b]2;t\x07";
        ops::call_by_name(ctx, root, "create", encode(&name.to_string()))
            .unwrap();
        let shown = String::from_utf8(stream.more(ctx).unwrap().0).unwrap();
        let name = if color { "a^[]2;t^G" } else { name };
        assert!(shown.contains(&format!(" {kind} {name}\n")), "{shown}");
        stream.close(ctx).unwrap();
        assert!(ops::info(ctx, result.stream).is_err());
        let core = String::from_utf8(common::bytes(ctx, "/sys/core")).unwrap();
        assert!(
            !core
                .lines()
                .any(|line| line.contains(&format!(" rd={} ", root.0))
                    && line.ends_with("watch=on"))
        );
        for path in ["/nowhere", "/module/fs/root/nothere"] {
            assert_eq!(line(ctx, &format!("watch {path}")).tier, 2);
        }
    }
}

/// More events on the log than the ring holds.
fn many(ctx: &dyn Calls) {
    for _ in 0..20 {
        ops::put(ctx, at(ctx, "/sys/log"), b"<6>quiet".to_vec()).unwrap();
    }
}

#[test]
fn a_reader_that_missed_events_is_told_once_and_goes_on() {
    let rig = Rig::new("watch-missed");
    rig.file("note", b"one\n");
    let host = common::host(&rig);
    let ctx = &host.own();
    ops::put(ctx, at(ctx, "/sys/limit/watch_ring"), b"8".to_vec()).unwrap();
    let note = at(ctx, "/module/fs/root/note");
    let write = |text: &[u8]| ops::put(ctx, note, text.to_vec()).unwrap();
    many(ctx);
    let open = |name| {
        let result = line(ctx, &format!("{name} /module/fs/root/note"));
        assert_eq!(result.tier, 0, "{result:?}");
        Open::stream(ctx, result.stream).unwrap()
    };
    let (mut watch, mut follow) = (open("watch"), open("follow"));
    let more = |stream: &mut Open| {
        String::from_utf8(stream.more(ctx).unwrap().0).unwrap()
    };
    // The server had more events before than it keeps: none was missed.
    assert_eq!(
        (more(&mut watch).as_str(), more(&mut follow).as_str()),
        ("", "one\n")
    );

    write(b"one\ntwo\n");
    many(ctx);
    let said = more(&mut watch);
    assert!(said.ends_with(" Overflow note: events were missed\n"), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
    assert_eq!(more(&mut follow), "two\n");
    assert_eq!(
        (more(&mut watch).as_str(), more(&mut follow).as_str()),
        ("", "")
    );

    write(b"one\ntwo\nthree\n");
    let said = more(&mut watch);
    assert!(said.ends_with(" Modify note\n"), "{said}");
    assert!(!said.contains("Overflow"), "{said}");
    assert_eq!(more(&mut follow), "three\n");
    watch.close(ctx).unwrap();
    follow.close(ctx).unwrap();
}
