//! Native marker folds stay local while two windows share one Buffer.

use super::{Session, exit_code, start};
use std::time::{Duration, Instant};

fn split_row(session: &Session, closed: bool) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let screen = session.screen(false);
        let row = screen.lines().nth(1).unwrap_or("");
        let (left, right) = row.split_once('│').unwrap_or(("", ""));
        if left.starts_with(if closed {
            "+--3 lines: head"
        } else {
            "head {{{"
        }) && right.starts_with("head {{{")
        {
            return;
        }
        assert!(Instant::now() < end, "split closed={closed}:\n{screen}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn marker_close_open_changes_one_native_split_and_keeps_saved_bytes() {
    let root = std::env::temp_dir()
        .join(format!("reovim-folds-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = b"head {{{\ninside\nend }}}\ntail\n";
    std::fs::write(root.join("note"), source).unwrap();
    let session = start(&root, "folds");
    session.wait("head {{{");
    session.capture("folds-open");
    session.keys("\x17v");
    split_row(&session, false);
    session.keys("zc");
    split_row(&session, true);
    session.capture("folds-one-split-closed");
    session.keys("gj");
    let end = Instant::now() + Duration::from_secs(5);
    while session
        .command(&["display-message", "-p", "-t", "signs", "#{cursor_y}"])
        .trim()
        != "2"
    {
        assert!(Instant::now() < end, "motion did not cross summary");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.capture("folds-motion-after-summary");
    session.keys("gkzo");
    split_row(&session, false);
    session.capture("folds-one-split-reopened");
    session.keys(":wa\r:qa\r");
    assert_eq!(exit_code(&root), "0");
    assert_eq!(std::fs::read(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}
