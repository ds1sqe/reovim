//! Declared log values retain timestamp, filter, rendering and follow policy.
mod common;
use common::{at, line, set, text};
use reovim_rig::Rig;
use reovim_sdk::{cell::Open, ops};

#[test]
fn stamp_delta_filters_and_color() {
    let rig = Rig::new("dmesg-values");
    let host = common::host(&rig);
    let ctx = &host.own();
    let first = text(ctx, "dmesg");
    assert!(first.starts_with("[    0.000000] load module=fs"), "{first}");
    for source in ["dmesg -t", "dmesg -r"] {
        assert_eq!(text(ctx, source).lines().next(), Some("load module=fs"));
    }
    for source in ["dmesg -T", "dmesg -H"] {
        let shown = text(ctx, source);
        assert!(shown.starts_with('['), "{shown}");
        assert!(shown.lines().next().unwrap().ends_with("] load module=fs"));
    }
    assert!(text(ctx, "dmesg -x").starts_with("kernel:info  : ["));
    assert!(
        text(ctx, "dmesg -tx").starts_with("kernel:info  : load module=fs\n")
    );
    assert!(text(ctx, "dmesg -d").starts_with("[    0.000000 <    0.000000>]"));
    assert!(
        text(ctx, "dmesg -dT")
            .lines()
            .next()
            .unwrap()
            .contains(" <    0.000000>] ")
    );
    assert_eq!(text(ctx, "dmesg -dH"), text(ctx, "dmesg -H"));
    assert!(text(ctx, "dmesg -dt").starts_with("[<    0.000000>]"));
    ops::put(ctx, at(ctx, "/sys/log"), b"<3>boom".to_vec()).unwrap();
    let kernel = text(ctx, "dmesg -tk");
    assert_eq!(kernel, text(ctx, "dmesg -t -f kernel"));
    assert!(!kernel.contains("boom"));
    assert_eq!(text(ctx, "dmesg -t -l err"), "boom\n");
    assert_eq!(text(ctx, "dmesg -t -l emerg"), "");
    let both = text(ctx, "dmesg -t -l \"err,info\"");
    assert!(both.contains("load module=fs\n") && both.ends_with("boom\n"));
    assert_eq!(line(ctx, "dmesg -l nope").tier, 2);
    set(ctx, "color", "true");
    let color = text(ctx, "dmesg");
    assert!(color.starts_with("\x1b[32m[    0.000000]\x1b[0m "));
    assert!(color.contains("\x1b[31mboom\x1b[0m\n"), "{color}");
    assert!(
        text(ctx, "dmesg -Hx")
            .starts_with("\x1b[2mkernel:info  : \x1b[0m\x1b[1;34m[")
    );
}

#[test]
fn trace_pairs_name_resources_apis_and_methods() {
    let rig = Rig::new("dmesg-trace-values");
    let mut client = rig.client();
    let root = client.resolve("/module/fs/root").unwrap();
    let level = client.resolve("/sys/loglevel").unwrap();
    client.write_all(level, b"debug".to_vec()).unwrap();
    client
        .call_by_name(root, "create", reovim_sdk::encode(&"made".to_string()))
        .unwrap();
    let host = common::host(&rig);
    let ctx = &host.own();
    let shown = text(ctx, "dmesg -t -l debug");
    let mut pair = shown.lines().filter(|line| {
        line.starts_with("call rd=/module/fs/root api=fs method=create ")
    });
    assert_eq!(
        pair.next(),
        Some("call rd=/module/fs/root api=fs method=create dispatch")
    );
    let reply = pair.next().unwrap();
    let spent = reply
        .strip_prefix(
            "call rd=/module/fs/root api=fs method=create reply took=",
        )
        .unwrap();
    let (span, bytes) = spent.split_once(" heap=").unwrap();
    assert!(
        span.ends_with('s') && span.starts_with(|c: char| c.is_ascii_digit())
    );
    assert!(bytes.starts_with(['+', '-']));
    assert!(pair.next().is_none());
    let (hash, declaration) = client
        .decls(root)
        .unwrap()
        .into_iter()
        .find(|(_, declaration)| declaration.api == "fs")
        .expect("the filesystem declares its creation API");
    let method =
        declaration.methods.iter().find(|m| m.name == "create").unwrap();
    let raw = text(ctx, "dmesg -r -l debug");
    let expected = format!(
        "call rd={} api={:016x} method={} dispatch",
        root.0, hash.0, method.number
    );
    assert!(raw.lines().any(|line| line == expected), "{raw}");
}

#[test]
fn followers_select_backlog_and_release_the_log_handle() {
    for fresh in [false, true] {
        let rig = Rig::new(&format!("dmesg-stream-{fresh}"));
        let host = common::host(&rig);
        let ctx = &host.own();
        let source = if fresh { "dmesg_follow -tW" } else { "dmesg_follow -t" };
        let result = line(ctx, source);
        assert_eq!(result.tier, 0, "{result:?}");
        let mut stream = Open::stream(ctx, result.stream).unwrap();
        let (initial, ended) = stream.more(ctx).unwrap();
        assert!(!ended);
        assert_eq!(initial.is_empty(), fresh);
        if !fresh {
            assert!(
                String::from_utf8(initial).unwrap().contains("load module=fs")
            );
        }
        ops::put(ctx, at(ctx, "/sys/log"), b"<3>later".to_vec()).unwrap();
        let (bytes, ended) = stream.more(ctx).unwrap();
        assert_eq!(bytes, b"later\n");
        assert!(!ended);
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        stream.close(ctx).unwrap();
        assert!(ops::info(ctx, result.stream).is_err());
        let core = String::from_utf8(common::bytes(ctx, "/sys/core")).unwrap();
        let log = at(ctx, "/sys/log");
        assert!(!core.lines().any(|line| line.starts_with("handle ")
            && line.contains(&format!(" rd={} ", log.0))));
    }
}

#[test]
fn a_long_log_shows_its_newest_and_counts_the_rest() {
    let rig = Rig::new("dmesg-long");
    let host = common::host(&rig);
    let ctx = &host.own();
    let limit = at(ctx, "/sys/limit/log_ring");
    ops::put(ctx, limit, b"8192".to_vec()).unwrap();
    let log = at(ctx, "/sys/log");
    for n in 0..5000 {
        ops::put(ctx, log, format!("<3>line {n}").into_bytes()).unwrap();
    }
    let shown = text(ctx, "log");
    let (first, rest) = shown.split_once('\n').unwrap();
    assert_eq!(rest.lines().count(), 4096);
    assert!(rest.contains("line 4999\n"));
    let left: u64 = rest.split(' ').next().unwrap().parse().unwrap();
    let said = format!(" log 5 {} earlier entries left out", left - 1);
    assert!(first.ends_with(&said), "{first}");
    let errors = text(ctx, "dmesg -t -l err");
    assert!(errors.contains(&format!("{} earlier entries", left - 1)));
    let since = text(ctx, &format!("log {}", left + 10));
    assert!(!since.contains("left out"), "nothing asked for is missing");
}
