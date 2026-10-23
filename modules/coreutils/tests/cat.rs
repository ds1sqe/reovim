//! Semantic behavior through the declared line service.
mod common;
use common::{line, set, text};
use reovim_rig::Rig;

#[test]
fn bytes_cwd_and_refusals() {
    let rig = Rig::new("cat-values");
    rig.file("one", b"first\n");
    rig.file("two", &[0, 255, b'x']);
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/deep", b"bottom");
    let host = common::host(&rig);
    let ctx = &host.own();
    assert_eq!(text(ctx, "cat /module/fs/root/one"), "first\n");
    let both = line(ctx, "cat /module/fs/root/one /module/fs/root/two");
    assert_eq!(both.tier, 0, "{both:?}");
    assert_eq!(both.output, b"first\n\0\xffx");
    assert_eq!(text(ctx, "cat /sys/loglevel"), "info");
    set(ctx, "cwd", "/module/fs/root");
    for path in ["sub/deep", "./sub/../sub/deep"] {
        assert_eq!(text(ctx, &format!("cat {path}")), "bottom");
    }
    let rd = common::at(ctx, "/module/fs/root/one");
    assert_eq!(text(ctx, &format!("cat \"rd:{}\"", rd.0)), "first\n");
    for source in ["cat /module/fs/root", "cat one /nowhere"] {
        let refused = line(ctx, source);
        assert_eq!(refused.tier, 2, "{refused:?}");
        assert_eq!(refused.output, b"");
    }
}

#[test]
fn a_counted_follower_reads_updates_and_closes_its_watch() {
    use reovim_sdk::{cell::Open, ops};
    let rig = Rig::new("cat-follow-value");
    rig.file("tail", b"first");
    let host = common::host(&rig);
    let ctx = &host.own();
    let result = line(ctx, "follow /module/fs/root/tail -n 1");
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    assert_eq!(stream.more(ctx).unwrap(), (b"first".to_vec(), false));
    assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
    let target = common::at(ctx, "/module/fs/root/tail");
    ops::put(ctx, target, b"firstsecond".to_vec()).unwrap();
    let (bytes, ended) = stream.more(ctx).unwrap();
    assert_eq!(bytes, b"second");
    assert!(ended);
    assert!(ops::info(ctx, result.stream).is_err());
    let core = String::from_utf8(common::bytes(ctx, "/sys/core")).unwrap();
    assert!(
        !core.lines().any(|line| line.contains(&format!(" rd={} ", target.0))
            && line.ends_with("watch=on"))
    );
}
