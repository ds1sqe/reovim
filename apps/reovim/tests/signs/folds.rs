//! Native marker folds stay local while two windows share one Buffer.

use super::{Session, saving_exit_code, start};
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
    assert_eq!(saving_exit_code(&root), "0");
    assert_eq!(std::fs::read(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}

fn headers(session: &Session, left: &str, right: &str) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let screen = session.screen(false);
        let row = screen.lines().nth(1).unwrap_or("");
        let a: String = row.chars().take(40).collect();
        let b: String = row.chars().skip(41).collect();
        if a.starts_with(left) && b.starts_with(right) {
            return;
        }
        assert!(Instant::now() < end, "{left}/{right}:\n{screen}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn fold_controls_column_click_and_wheel_keep_native_splits_independent() {
    let root = std::env::temp_dir()
        .join(format!("reovim-fold-controls-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = format!(
        "head {{{{{{\ninside\nend }}}}}}\ntail\n{}",
        "more\n".repeat(40)
    );
    std::fs::write(root.join("note"), &source).unwrap();
    let session = start(&root, "fold-controls");
    session.wait("head {{{");
    session.keys(":set fdc=1\rzM\x17v");
    headers(&session, "++--3 lines:", "++--3 lines:");
    session.capture("fold-controls-both-closed");
    session.keys("zR");
    headers(&session, "-head {{{", "++--3 lines:");
    session.capture("fold-controls-one-open");
    session.keys("zM");
    headers(&session, "++--3 lines:", "++--3 lines:");
    session.keys("\x1b[<0;42;2M\x1b[<0;42;2m");
    headers(&session, "++--3 lines:", "-head {{{");
    session.capture("fold-controls-click-other-open");
    session.keys("\x1b[<65;2;2M");
    headers(&session, " more", "-head {{{");
    session.capture("fold-controls-wheel-closed-window");
    session.keys("\x1b[<64;2;2M");
    headers(&session, "++--3 lines:", "-head {{{");
    session.capture("fold-controls-wheel-return");
    session.keys(":wa\r:qa\r");
    assert_eq!(saving_exit_code(&root), "0");
    assert_eq!(std::fs::read_to_string(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_indent_change_refolds_and_undo_saves_the_original_bytes() {
    let root = std::env::temp_dir()
        .join(format!("reovim-indent-folds-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source =
        concat!("root\n  head\n    inner\n    body\n", "  tail\nend\n");
    std::fs::write(root.join("note"), source).unwrap();
    let session = start(&root, "indent");
    session.wait("head");
    session.keys(":set sw=2 ts=4 fdm=indent fdc=2\r");
    session.wait("│-│ │ inner");
    session.capture("indent-open");
    session.keys("zM");
    session.wait("+--4 lines:");
    session.capture("indent-closed");
    session.keys("zR2G0>>");
    session.wait("--│ │ head");
    session.capture("indent-edited-level");
    session.keys("u");
    session.wait("- │ head");
    session.capture("indent-undo-open");
    session.keys("zM");
    session.wait("+--4 lines:");
    session.capture("indent-undo-refolded");
    session.keys(":w\r:qa\r");
    assert_eq!(saving_exit_code(&root), "0");
    assert_eq!(std::fs::read_to_string(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_syntax_fold_keys_progress_while_parsing_and_save_typed_bytes() {
    let root = std::env::temp_dir()
        .join(format!("reovim-syntax-folds-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let project =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(
        std::process::Command::new(project.join("scripts/syntax-install.sh"))
            .arg("rust")
            .env("REOVIM_SYNTAX_MODULE", project.join("target/syntax.rvm"))
            .env(
                "REOVIM_SYNTAX_PARSER_DIR",
                project.join("target/syntax/site/parser")
            )
            .env(
                "REOVIM_SYNTAX_CACHE_DIR",
                project.join("target/syntax/sources")
            )
            .status()
            .unwrap()
            .success()
    );
    let source =
        format!(
        concat!("fn target() {{ // {{{{{{\n  retained();\n",
            "{}}} // }}}}}}\nfn tail() {{}}\n"),
        "                                                                \n"
            .repeat(12_000)
    );
    std::fs::write(root.join("note.rs"), &source).unwrap();
    let session = start(&root, "syntax-folds");
    session.wait("fn target");
    session.keys("zc");
    session.wait("+--12003 lines:");
    session.capture("syntax-marker-closed");
    let start = Instant::now();
    session.keys(":set fdm=syntax fdl=0\rzR");
    session.wait("retained();");
    let open_ns = start.elapsed().as_nanos();
    session.capture("syntax-zr-open");
    let start = Instant::now();
    session.keys("zc");
    session.wait("+--12003 lines:");
    let close_ns = start.elapsed().as_nanos();
    session.capture("syntax-zc-closed");
    let start = Instant::now();
    session.keys("A // edit\x1bza");
    session.wait("// edit");
    session.wait("retained();");
    let toggle_ns = start.elapsed().as_nanos();
    session.capture("syntax-pending-edit-za");
    let samples = format!(
        concat!(
            "set_syntax_zR_input_terminal_frame_ns {}\n",
            "zc_input_terminal_frame_ns {}\n",
            "edit_za_input_terminal_frame_ns {}\n"
        ),
        open_ns, close_ns, toggle_ns
    );
    println!("{samples}");
    if let Some(path) = std::env::var_os("REOVIM_SIGN_CAPTURE") {
        std::fs::write(
            std::path::Path::new(&path).join("syntax-key-timings.txt"),
            &samples,
        )
        .unwrap();
    }
    session.keys(":w\r:qa\r");
    assert_eq!(saving_exit_code(&root), "0");
    assert_eq!(
        std::fs::read_to_string(root.join("note.rs")).unwrap(),
        source.replacen('\n', " // edit\n", 1)
    );
    std::fs::remove_dir_all(root).unwrap();
}
