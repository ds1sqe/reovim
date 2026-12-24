//! What a window costs over one long line, in a process of its own: the
//! peak is the whole process's.
#![cfg(target_os = "linux")]

use reovim_client::dev::{self, Clip, Table};
use reovim_client_tui::Tui;
use reovim_rig::{Rig, Seen, Stub};

/// The most memory this process had so far, in MiB.
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:")).unwrap();
    let digits = line.split_whitespace().nth(1).unwrap();
    digits.parse::<usize>().unwrap() / 1024
}

#[test]
fn a_frame_takes_memory_for_its_window_and_not_for_the_line() {
    let rig = Rig::new("long-line");
    let text = "one\ttwo ".repeat(1 << 18);
    rig.file("note", text.as_bytes());
    let host = rig.host();
    let table: Table =
        Box::new(|_| Some(("stub".into(), Stub::booted(&Seen::default(), ""))));
    let dev = dev::boot(&host, table, Clip::none(), "", Some("note"), None, "")
        .unwrap();
    let before = peak();
    let mut tui = Tui::open(host, dev).unwrap();
    let frame = tui.frame(40, 5).unwrap();
    assert!(frame.lines[0].contains("one     two one"), "{:?}", frame.lines);
    // The line has 2 MiB. A cell for each of its bytes took 500 MiB.
    let taken = peak() - before;
    assert!(taken < 100, "{taken} MiB for one frame of a line of 2 MiB");
}
