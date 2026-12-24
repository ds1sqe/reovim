//! Idle expiry uses retained looks in the unchanged native event loop.

use super::{Session, cursor_x, exit_code, quoted, start};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const FLASH: &str = "48;2;252;224;148m";

/// Yank a line and wait for its flash in what the editor writes. The pane
/// may show it between two looks of a test on a busy machine.
fn yank(session: &Session, written: &Path) {
    let output = || std::fs::read(written).unwrap_or_default();
    let before = output().len();
    session.keys("yy");
    let end = Instant::now() + Duration::from_secs(5);
    while !String::from_utf8_lossy(&output()[before..]).contains(FLASH) {
        assert!(Instant::now() < end, "no flash: {}", session.screen(true));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn expired(session: &Session) {
    let end = Instant::now() + Duration::from_secs(5);
    while session.screen(true).contains(FLASH) {
        assert!(Instant::now() < end, "stays: {}", session.screen(true));
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// How long `key` takes to move the cursor to `column`.
fn latency(session: &Session, key: &str, column: &str) -> Duration {
    let started = Instant::now();
    session.keys(key);
    while cursor_x(session) != column {
        assert!(started.elapsed() < Duration::from_secs(5), "{key} is lost");
        std::thread::sleep(Duration::from_millis(2));
    }
    started.elapsed()
}

/// How often a looks provider was read, and the longest turn of the editor
/// since the sample before this one.
fn sampled(root: &Path, sample: u64) -> (u64, Duration) {
    std::fs::write(root.join("sample"), sample.to_string()).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let answer =
            std::fs::read_to_string(root.join("sampled")).unwrap_or_default();
        if let Some(told) = answer.strip_prefix(&format!("{sample} "))
            && let Some((reads, longest)) = told.split_once(' ')
        {
            let longest = Duration::from_nanos(longest.parse().unwrap());
            return (reads.parse().unwrap(), longest);
        }
        assert!(Instant::now() < end, "counter sample {sample}: {answer}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn yank_expires_without_a_key_or_provider_read_then_handles_input() {
    let root = std::env::temp_dir()
        .join(format!("reovim-yank-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = b"alpha beta\nsecond\n";
    std::fs::write(root.join("note"), source).unwrap();
    let session = start(&root, "yank");
    session.wait("alpha beta");
    let ready = Instant::now() + reovim_rig::DISK_WAIT;
    while !root.join("settled").exists() {
        assert!(Instant::now() < ready, "insert resolver did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
    let written = root.join("written");
    let pipe = format!("cat > {}", quoted(&written));
    session.command(&["pipe-pane", "-t", "signs", "-O", &pipe]);
    let yanked = Instant::now();
    yank(&session, &written);
    session.capture("yank-immediate");
    let (first, _) = sampled(&root, 1);
    assert!(first > 0);
    expired(&session);
    // A late look makes it longer, never shorter.
    let stayed = yanked.elapsed();
    assert!(stayed >= Duration::from_millis(80), "gone after {stayed:?}");
    session.capture("yank-expired");
    let (later, _) = sampled(&root, 2);
    assert_eq!(later, first, "expiry queried a looks provider");
    // Seen from here, other programs make some keys late.
    let limit = Duration::from_millis(100);
    let mut next = latency(&session, "l", "1");
    for (key, column) in [("h", "0"), ("l", "1")].repeat(5) {
        if next < limit {
            break;
        }
        yank(&session, &written);
        expired(&session);
        next = latency(&session, key, column);
    }
    assert!(next < limit, "next key waited after expiry: {next:?}");
    // In the editor's own time not even the first one may be.
    let (_, longest) = sampled(&root, 3);
    assert!(longest < limit, "a turn after expiry took {longest:?}");
    session.capture("yank-next-key");
    if let Some(path) = std::env::var_os("REOVIM_SIGN_CAPTURE") {
        std::fs::write(
            Path::new(&path).join("yank-counters.txt"),
            format!(
                "first {first}\nexpired {later}\nnext_key_ns {}\n\
                 longest_turn_ns {}\n",
                next.as_nanos(),
                longest.as_nanos(),
            ),
        )
        .unwrap();
    }
    session.keys(":qa\r");
    assert_eq!(exit_code(&root), "0");
    assert_eq!(std::fs::read(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}
