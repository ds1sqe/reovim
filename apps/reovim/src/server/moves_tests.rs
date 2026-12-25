//! Moves in a view over 64 MiB while the server says nothing.

use super::*;

/// A file whose first and last row are to be told apart from the rest.
fn large() -> Vec<u8> {
    let mut file = vec![b'x'; 65 << 20];
    file[..8].copy_from_slice(b"OPQRSTUV");
    file
}

/// The rows at the end are not in hand, and the server's are old while an
/// edit is on its way: the keys behind the move wait with it.
#[test]
fn keys_behind_a_far_move_change_the_rows_it_comes_to() {
    let mut file = large();
    let keys = "r5Gr4ggr6";
    let disk = late("late-moves", &file, ":mount hex<CR>10l", keys);
    file[0] = 0x6f;
    let last = file.len() - 16;
    file[last] = 0x48;
    let changed = |at: &usize| disk[*at] != file[*at];
    assert_eq!((0..file.len()).find(changed), None, "{:x?}", &disk[..2]);
}

#[test]
fn a_far_move_that_waits_ends_at_ctrl_c() {
    let mut file = large();
    let (rig, ()) = beside_silence("stop-move", &file, |host, tui, server| {
        typed(tui, ":mount hex<CR>10l");
        turns(host, tui);
        server.store(SILENT, Ordering::SeqCst);
        typed(tui, "r5Gr4");
        turns(host, tui);
        let row = tui.frame(80, 24).unwrap().status;
        assert!(row.contains("waiting for write (2 queued)"), "{row}");
        typed(tui, "<C-c>");
        turn(host, tui);
        typed(tui, "lr1");
        server.store(SPEAKS, Ordering::SeqCst);
        turns(host, tui);
        typed(tui, ":w<CR>");
        written(host, tui);
    });
    file[0] = 0x51;
    assert!(rig.disk("file") == file, "{:x?}", &rig.disk("file")[..2]);
}

/// Its keys would change the place that it leaves the cursor at.
#[test]
fn nothing_behind_a_command_the_large_view_lacks_changes_it() {
    let mut file = large();
    let (rig, ()) = beside_silence("no-command", &file, |host, tui, server| {
        let lacks = "Unsupported command in a paged view";
        typed(tui, ":mount hex<CR>10l");
        turns(host, tui);
        for search in ["/r1<CR>", "?r1<CR>"] {
            typed(tui, search);
            let row = tui.frame(80, 24).unwrap().status;
            assert!(row.contains(lacks), "{search} {row}");
            assert!(!row.contains("[+]"), "{search} {row}");
        }
        for (digit, refused) in [
            (1, "zf"),
            (2, ":$<CR>"),
            (3, ":%d<CR>"),
            (4, ":set foldmethod=indent<CR>"),
            (5, "<C-f>"),
        ] {
            server.store(SILENT, Ordering::SeqCst);
            // The edit makes the move wait, and the rest behind it.
            typed(tui, &format!("<Esc>ggr{digit}G{refused}lr4h"));
            server.store(SPEAKS, Ordering::SeqCst);
            turns(host, tui);
            let row = tui.frame(80, 24).unwrap().status;
            assert!(row.contains("in a paged view"), "{refused} {row}");
        }
        // A refusal is about its own key, not about the next one.
        typed(tui, "<Esc><C-f><Esc>r4<Esc>:w<CR>");
        written(host, tui);
    });
    file[0] = 0x5f;
    let last = file.len() - 16;
    file[last] = 0x48;
    let disk = rig.disk("file");
    let changed = |at: &usize| disk[*at] != file[*at];
    assert_eq!((0..file.len()).find(changed), None);
}
