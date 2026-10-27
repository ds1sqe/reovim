//! Idle expiry uses retained looks in the unchanged native event loop.

use super::{Session, cursor_x, exit_code, start};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn flash(session: &Session, present: bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while session.screen(true).contains("48;2;252;224;148m") != present {
        assert!(
            Instant::now() < end,
            "flash={present}: {}",
            session.screen(true)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn reads(root: &Path, sample: u64) -> u64 {
    std::fs::write(root.join("sample"), sample.to_string()).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let answer =
            std::fs::read_to_string(root.join("sampled")).unwrap_or_default();
        if let Some(reads) = answer.strip_prefix(&format!("{sample} ")) {
            return reads.parse().unwrap();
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
    let ready = Instant::now() + Duration::from_secs(5);
    while !root.join("settled").exists() {
        assert!(Instant::now() < ready, "insert resolver did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
    let yanked = Instant::now();
    session.keys("yy");
    flash(&session, true);
    session.capture("yank-immediate");
    let first = reads(&root, 1);
    assert!(first > 0);
    std::thread::sleep(
        (yanked + Duration::from_millis(80))
            .saturating_duration_since(Instant::now()),
    );
    flash(&session, true);
    session.capture("yank-80ms");
    flash(&session, false);
    session.capture("yank-expired");
    let expired = reads(&root, 2);
    assert_eq!(expired, first, "expiry queried a looks provider");
    let started = Instant::now();
    session.keys("l");
    let end = started + Duration::from_millis(100);
    while cursor_x(&session) != "1" {
        assert!(Instant::now() < end, "next key waited after expiry");
        std::thread::sleep(Duration::from_millis(2));
    }
    let latency = started.elapsed();
    session.capture("yank-next-key");
    if let Some(path) = std::env::var_os("REOVIM_SIGN_CAPTURE") {
        std::fs::write(
            Path::new(&path).join("yank-counters.txt"),
            format!(
                "first {first}\nexpired {expired}\nnext_key_ns {}\n",
                latency.as_nanos(),
            ),
        )
        .unwrap();
    }
    session.keys(":qa\r");
    assert_eq!(exit_code(&root), "0");
    assert_eq!(std::fs::read(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}
