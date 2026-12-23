//! The scripts that drive the editor in tmux give a save long to reach
//! the disk and a quit without one a few seconds; what never ends still
//! fails them, and says so.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

/// `script` over an editor that shows its file and then never leaves, as
/// one that hangs does. It answers `cli` with `answer`, and a save has
/// `seconds`. What the script leaves goes with the test's directory.
fn stuck(script: &str, args: &[&str], answer: &str, seconds: &str) -> Output {
    let test = std::thread::current().name().unwrap().to_owned();
    let rig = reovim_rig::Rig::new(&test);
    let editor = rig.dir().join("editor");
    let shows = format!(
        "#!/bin/sh\n[ \"$1\" = cli ] && {{ {answer}; exit; }}\n\
         printf '%s  1:1  r1\\n' \"${{1##*/}}\"\nexec sleep 20\n"
    );
    std::fs::write(&editor, shows).unwrap();
    std::fs::set_permissions(&editor, PermissionsExt::from_mode(0o755))
        .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Command::new(root.join("apps/reovim").join(script))
        .arg(&editor)
        .args(args)
        .env("REOVIM_DISK_SECONDS", seconds)
        .env("REOVIM_RUNS", rig.dir())
        .output()
        .unwrap()
}

/// What parity said of `case`, which it must have failed.
fn parity(case: &str, answer: &str, seconds: &str) -> String {
    let run = stuck("parity.sh", &[case], answer, seconds);
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    String::from_utf8(run.stdout).unwrap()
}

#[test]
fn parity_names_a_case_whose_save_never_ends() {
    let said = parity("zz", "echo idle", "1");
    assert!(said.contains("zz: did not exit"), "{said}");
    let said = parity("leave-write", "echo running", "1");
    assert!(said.contains("leave-write: still writing"), "{said}");
}

#[test]
fn parity_gives_a_quit_without_a_save_a_few_seconds() {
    // The editor would leave after 20, which a save may take.
    let said = parity("cq", "echo idle", "60");
    assert!(said.contains("cq: did not exit"), "{said}");
}

#[test]
fn parity_names_a_case_it_cannot_ask_for_a_save() {
    let said = parity("cq", "false", "1");
    assert!(said.contains("cq: cannot tell whether it saves"), "{said}");
}

#[test]
fn smoke_names_a_pane_whose_save_never_ends() {
    let run = stuck("smoke.sh", &[], "echo idle", "1");
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let said = String::from_utf8(run.stderr).unwrap();
    assert!(said.contains("commit did not end"), "{said}");
}
