//! A window that is behind refuses only what changes or writes its text.

use reovim_rig::lines;

use super::behind::W12;
use super::{Scene, Step, View, completed, peer};

const WINDOWS: &[&str] = &[
    "<C-w>s",
    "<C-w>j",
    "<C-w>k",
    "<C-w>c",
    ":vsplit<CR>",
    "<C-w>l",
    "<C-w>w",
    "<C-w>x",
    "<C-w>=",
    ":only<CR>",
    ":split other<CR>",
    "<C-w>p",
    "<C-w>p",
    "yy",
    ":close<CR>",
    ":new<CR>",
    ":q<CR>",
    ":tabnew other<CR>",
    "gt",
    ":tabprevious<CR>",
    ":tabnext<CR>",
    "gt",
    ":tabclose<CR>",
    ":set number<CR>",
    ":set nonumber<CR>",
    ":buffers<CR>",
    ":jumps<CR>",
    ":q<CR>",
    ":options<CR>",
    "<Esc>",
];

const TEXT: &[&str] = &[
    ":split other<CR>",
    ":only<CR>",
    ":bnext<CR>",
    ":bnext<CR>",
    ":e #<CR>",
    "<C-^>",
    "j",
    "5j",
    "w",
    "$",
    "G",
    "gg",
    "<C-d>",
    "<C-u>",
    "<C-f>",
    "<C-b>",
    "3<C-e>",
    "<C-y>",
    "zt",
    "zz",
    "zb",
    "gj",
    "M",
    "/two<CR>",
    "n",
    "*",
    "yiw",
    "Vjy",
    "ggvjj<Esc>",
    "gv<Esc>",
    "zfj",
    "zo",
    "zc",
    "zE",
    "qajq",
    "3@a",
    "qa<C-w>s<C-w>jq",
    "@a",
    ":only<CR>",
];

/// A window with an edit of its own, and `behind` the edit of a peer.
fn edited(view: View, behind: bool) -> Scene {
    let side = if behind { "behind" } else { "level" };
    let name = format!("looking-{view:?}-{side}");
    let mut scene = match view {
        View::Text => {
            let line = |n| format!("one two {n}\n");
            let text: String = (1..=60).map(line).collect();
            Scene::with_bytes(
                &name,
                reovim_module_hex::boot(""),
                text.as_bytes(),
            )
        }
        View::Hex | View::Paged => view.open(),
    };
    let search = reovim_module_search::boot("");
    scene.host.load("search", search.module, search.drivers).unwrap();
    if behind {
        let (host, mut tui) = peer(&scene);
        let theirs =
            if view == View::Text { "Grx" } else { ":mount hex<CR>12lrB" };
        completed(&host, &mut tui, theirs);
    }
    scene.go(view.edit().0);
    assert_eq!(scene.editor.message().starts_with(W12), behind, "{view:?}");
    scene
}

/// What the person sees but for the last row, which may say W12 again.
/// The unsent digits of a view stand as typed, so only its shape counts.
fn seen(
    view: View,
    scene: &mut Scene,
) -> (String, (usize, usize), Vec<String>) {
    let mut rows = lines(&mut scene.tui);
    rows.pop();
    if view != View::Text {
        let shape = |row: &String| "x".repeat(row.chars().count());
        rows = rows.iter().map(shape).collect();
        let text = scene.editor.text().len().to_string();
        return (text, scene.editor.position(), rows);
    }
    (scene.editor.text(), scene.editor.position(), rows)
}

/// Every step ends as it does where no other Client has edited the text.
fn walked(view: View, steps: &[&str]) {
    let (mut mine, mut level) = (edited(view, true), edited(view, false));
    for keys in steps {
        mine.go(keys);
        level.go(keys);
        let said = mine.editor.message();
        let case = format!("{view:?} {keys}: {said}");
        assert_eq!(seen(view, &mut mine), seen(view, &mut level), "{case}");
    }
}

#[test]
fn a_text_that_is_behind_can_be_walked_and_shown_in_windows() {
    walked(View::Text, TEXT);
    walked(View::Text, WINDOWS);
}

#[test]
fn a_view_that_is_behind_can_be_shown_in_windows() {
    walked(View::Hex, WINDOWS);
    walked(View::Paged, WINDOWS);
}

fn refused(view: View, keys: &str) {
    let mut scene = edited(view, true);
    let (text, disk) = (scene.editor.text(), scene.rig.disk("f"));
    let end = if keys.starts_with(':') { "<CR>" } else { "" };
    let step = scene.go(&format!("{keys}{end}"));
    let case = format!("{view:?} {keys}");
    assert_ne!(step, Step::Quit(0), "{case}");
    assert_eq!(scene.editor.text(), text, "{case}");
    assert_eq!(scene.rig.disk("f"), disk, "{case}");
    let said = scene.editor.message();
    let asks = ["W12: ", "E37: ", "E89: "];
    let told = asks.iter().any(|word| said.starts_with(word));
    assert!(told, "{case}: {said}");
}

#[test]
fn what_a_window_behind_refuses_keeps_its_text() {
    for keys in [
        ":w", ":up", ":wa", ":wq", ":x", ":xa", ":e", ":bd", ":q", ":qa",
        ":umount", "u", "<C-r>", "ZZ",
    ] {
        refused(View::Text, keys);
        refused(View::Hex, keys);
    }
}

/// The draft of a view goes with its last window, and the edit with it.
#[test]
fn a_view_behind_with_an_edit_keeps_its_last_window() {
    for (layout, keys) in [
        (":split other<CR><C-w>j", ":close<CR>"),
        (":split other<CR><C-w>j", ":q<CR>"),
        (":split other<CR><C-w>j", ":bd<CR>"),
        (":split other<CR>", ":only<CR>"),
        (":tabnew other<CR>gt", ":tabclose<CR>"),
        (":tabnew other<CR>", ":tabonly<CR>"),
        ("", ":e other<CR>"),
    ] {
        let mut scene = edited(View::Hex, true);
        scene.go(layout);
        let shown = lines(&mut scene.tui);
        scene.go(keys);
        let said = scene.editor.message();
        assert!(said.starts_with(['W', 'E']), "{layout}{keys}: {said}");
        let elsewhere = keys.ends_with("only<CR>");
        assert_eq!(said.ends_with(": \"f\""), elsewhere, "{said}");
        let after = lines(&mut scene.tui);
        let rows = after.len() - 1;
        assert_eq!(after[..rows], shown[..rows], "{layout}{keys}: {said}");
    }
}

/// All rows but the last, which has the message.
fn shown(scene: &mut Scene) -> Vec<String> {
    let mut rows = lines(&mut scene.tui);
    rows.pop();
    rows
}

/// Two windows on one view that is behind, and what closes both.
const BOTH: &[(&str, &str)] = &[
    (":split<CR>:tabnew other<CR>gt", ":tabclose<CR>"),
    (":split<CR>:tabnew other<CR>", ":tabclose 1<CR>"),
    (":split<CR>:tabnew other<CR>", ":tabonly<CR>"),
    (":split<CR>:split other<CR>", ":only<CR>"),
    (":split<CR>:tabnew other<CR>gt", ":qa<CR>"),
];

#[test]
fn windows_that_close_together_keep_a_view_with_an_edit() {
    for (layout, keys) in BOTH {
        let mut scene = edited(View::Hex, true);
        let text = scene.editor.text();
        scene.go(layout);
        let before = shown(&mut scene);
        let step = scene.go(keys);
        let case = format!("{layout}{keys}: {}", scene.editor.message());
        assert_ne!(step, Step::Quit(0), "{case}");
        assert!(scene.editor.message().starts_with(['W', 'E']), "{case}");
        assert_eq!(shown(&mut scene), before, "{case}");
        // The tabs still work, and the edit is there.
        scene.go("gtgt");
        assert_eq!(shown(&mut scene), before, "{case}, gt");
        if scene.editor.text() == "other\n" {
            scene.go("gt<C-w>j");
        }
        assert_eq!(scene.editor.text(), text, "{case}");
        // Once the edit is dropped, they close.
        scene.go(":e!<CR>");
        scene.go(":tabnew other<CR>:tabonly<CR>");
        let left = shown(&mut scene);
        assert!(left[0].starts_with("other"), "{case}: {left:?}");
        assert!(left[1..].iter().all(|row| row.trim().is_empty()), "{case}");
    }
}

/// `!` drops the edit, and nothing else of the tab stays behind.
#[test]
fn a_forced_close_of_a_tab_drops_the_view_whole() {
    for layout in ["", "<C-w>s", "<C-w>s<C-w>s"] {
        let mut scene = edited(View::Hex, true);
        scene.go(&format!("{layout}:tabnew other<CR>gt:tabclose!<CR>"));
        let said = scene.editor.message();
        assert_eq!(scene.editor.text(), "other\n", "{layout}: {said}");
        scene.go("gt");
        assert_eq!(scene.editor.message(), "", "{layout}: {said}");
        assert_eq!(scene.go(":qa!<CR>"), Step::Quit(0), "{layout}: {said}");
    }
}

/// The text below a view has edits of its own, which stay when the view
/// gives way to it.
#[test]
fn a_text_behind_beside_its_view_keeps_its_edit() {
    for (layout, keys) in [
        (":split f<CR>", "<C-w>j:umount<CR>"),
        (":split f<CR>", ":close<CR>:umount<CR>"),
        (":split f<CR>", ":close<CR>:e f<CR>"),
        (":split f<CR>", ":e other<CR><C-w>j:e f<CR>"),
        (":split f<CR>", "<C-w>j:close<CR>"),
        (":tabnew f<CR>", ":tabclose<CR>:e f<CR>"),
    ] {
        let mut scene = View::Text.open();
        scene.go(&format!(":mount hex<CR>{layout}"));
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, "rP");
        scene.go("rM");
        assert_eq!(scene.editor.text(), "Mou\n", "{layout}");
        scene.go(keys);
        let said = scene.editor.message();
        assert_eq!(scene.editor.text(), "Mou\n", "{layout}{keys}: {said}");
        // The window of the text itself said so before.
        let before = keys.ends_with(":close<CR>");
        assert!(before || said.starts_with(W12), "{layout}{keys}: {said}");
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.text(), "Pou\n", "{layout}{keys}: :e!");
    }
}

#[test]
fn a_paged_view_behind_with_an_edit_keeps_its_last_window() {
    for keys in [":close<CR>", "<C-w>k:only<CR>"] {
        let name = "looking-paged-last";
        let mut scene = Scene::sized(name, 68_000_000, false);
        scene.go(":split other<CR><C-w>j:mount hex<CR>");
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, ":mount hex<CR>12lrB");
        scene.go(View::Paged.edit().0);
        let before = shown(&mut scene);
        scene.go(keys);
        let said = scene.editor.message();
        assert!(said.starts_with(W12), "{keys}: {said}");
        assert_eq!(shown(&mut scene), before, "{keys}: {said}");
    }
}

/// The other windows on the view keep its edit.
#[test]
fn a_view_behind_closes_where_another_window_stays() {
    for keys in [":close<CR>", ":only<CR>"] {
        let mut scene = edited(View::Hex, true);
        let text = scene.editor.text();
        scene.go("<C-w>s<C-w>s");
        scene.go(keys);
        let said = scene.editor.message();
        assert!(!said.starts_with('E'), "{keys}: {said}");
        assert_eq!(scene.editor.text(), text, "{keys}: {said}");
    }
}

/// The draft of a text stays without a window, and its edit with it.
#[test]
fn a_text_behind_is_found_again_after_its_windows_closed() {
    for (layout, keys) in BOTH {
        let mut scene = edited(View::Text, true);
        let text = scene.editor.text();
        scene.go(layout);
        assert_ne!(scene.go(keys), Step::Quit(0), "{keys}");
        scene.go(":e f<CR>");
        assert_eq!(scene.editor.text(), text, "{layout}{keys}");
        scene.go(":tabnew other<CR>:tabprevious<CR>");
        assert_eq!(scene.editor.text(), text, "{layout}{keys}: tabs");
    }
}

/// No edit is sent while Insert goes on, so nothing else has told of it.
/// `:e!` typed after that is for the other file.
#[test]
fn an_edit_typed_just_before_the_window_is_left_is_told_of() {
    let mut scene = View::Text.open();
    scene.go(":split other<CR><C-w>j");
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP");
    scene.go("iM<C-k>");
    assert_eq!(scene.editor.text(), "other\n");
    let told = "W12: \"f\" changed in another Client, mine kept";
    assert_eq!(scene.editor.message(), told);
    scene.go("<Esc><C-w>j<C-w>k");
    assert_eq!(scene.editor.message(), "");
    scene.go("<C-w>j");
    assert_eq!(scene.editor.text(), "Myou\n");
}
