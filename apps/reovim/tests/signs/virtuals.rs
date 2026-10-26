//! Virtual cells go through the same native tty, owner and display loop.

use super::{Session, cursor_x, start};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

fn cursor(session: &Session, column: &str, position: &str) {
    let end = Instant::now() + Duration::from_secs(5);
    while cursor_x(session) != column
        || !session.screen(false).contains(position)
    {
        assert!(
            Instant::now() < end,
            "cursor={}, wanted {column}/{position}:\n{}",
            cursor_x(session),
            session.screen(false)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn point(session: &Session, row: usize, col: usize) {
    session.keys(&format!("\x1b[<0;{col};{row}M\x1b[<0;{col};{row}m"));
}

#[test]
fn virtual_cells_move_and_save_through_the_native_terminal() {
    let root = std::env::temp_dir()
        .join(format!("reovim-virtuals-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut source = String::from("alpha beta\nsecond\n");
    for i in 3..=100 {
        writeln!(source, "line {i}").unwrap();
    }
    std::fs::write(root.join("note"), &source).unwrap();
    let session = start(&root, "virtuals");
    session.wait("alpha <hint>beta diagnostic");
    session.capture("virtual-placements");
    point(&session, 3, 9);
    cursor(&session, "12", "1:7");
    session.capture("inline-anchor");
    point(&session, 3, 3);
    cursor(&session, "2", "1:3");
    point(&session, 3, 15);
    cursor(&session, "14", "1:9");
    for (row, col) in [(3, 20), (2, 1), (4, 1)] {
        point(&session, row, col);
        session.keys("h");
        cursor(&session, "13", "1:8");
        session.keys("l");
        cursor(&session, "14", "1:9");
    }
    session.keys("0gj");
    cursor(&session, "0", "2:1");
    session.capture("screen-row-next");
    session.keys("gk");
    cursor(&session, "0", "1:1");
    session.keys("\x04");
    cursor(&session, "0", "11:1");
    session.capture("half-page");
    session.keys("\x15");
    cursor(&session, "0", "1:1");
    session.keys(":wq\r");
    let end = Instant::now() + Duration::from_secs(5);
    while !root.join("exit").exists() {
        assert!(Instant::now() < end, "child did not save/exit");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(root.join("exit")).unwrap().trim(), "0");
    assert_eq!(std::fs::read_to_string(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}
