//! Unset probes preserve syntax without recording diagnostic observations.
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, ops};

use super::{Rig, editor, frame, install, load, settled};

#[test]
fn native_unset_probes_record_no_observations() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        let dir = install();
        let status = std::process::Command::new(
            std::env::current_exe().unwrap(),
        )
        .args([
            "--exact",
            "background::probes::native_unset_probes_record_no_observations",
            "--nocapture",
        ])
        .env("REOVIM_PAINT_CHILD", "1")
        .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
        .env_remove("REOVIM_PERF_PROBES")
        .status()
        .unwrap();
        assert!(status.success());
        return;
    }
    assert!(std::env::var_os("REOVIM_PERF_PROBES").is_none());
    let rig = Rig::new("syntax-unset-probes");
    rig.file("note.rs", b"fn main() {}\n");
    load(&rig, None);
    let (host, mut tui, vim) = editor(&rig, "note.rs");
    settled(&host, &mut tui, &vim);
    let screen = frame(&mut tui);
    super::super::colour(&screen, 0, "fn", "keyword");
    let own = host.own();
    let rd =
        cell::resolve(&own, super::super::ROOT, "/module/syntax/perf").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let bytes = ops::whole(&own, h).unwrap();
    let snapshot = String::from_utf8(bytes).unwrap();
    assert!(snapshot.lines().any(|line| line == "enabled 0"));
    for line in snapshot.lines() {
        let (key, value) = line.split_once(' ').unwrap();
        if key.ends_with("attempts") || key.ends_with("timed") {
            assert_eq!(value, "0", "disabled diagnostic observation: {key}");
        }
    }
    ops::close(&own, h).unwrap();
}
