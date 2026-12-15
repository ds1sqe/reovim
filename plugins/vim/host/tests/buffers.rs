//! Buffer navigation, saving and closure through the Client's drafts.
mod common;
use common::completed as typed;

use std::cell::Cell;
use std::rc::Rc;

use common::cat;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::{Key, NONE};
use reovim_client_region::{Region, drafted};
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{Error, Rd};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, Seen, Stub, lines, opened, said, status};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};
use reovim_text_api::history;

const E37: &str = "E37: No write since last change (add ! to override)";
const W12: &str =
    "W12: changed in another Client. :w! keeps mine, :e! takes theirs";

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
    asks: Rc<Cell<usize>>,
}

impl Scene {
    fn new(name: &str, file: Option<&str>) -> Self {
        let rig = Rig::new(name);
        rig.file("a", b"abc\ndef\n");
        rig.file("b", b"ghi\njkl\n");
        rig.file("c", b"mno\npqr\n");
        std::fs::create_dir(rig.dir().join("sub")).unwrap();
        std::fs::create_dir(rig.dir().join("elsewhere")).unwrap();
        let host = rig.utilities();
        let editor = Editor::new();
        let held = editor.clone();
        let asks = Rc::new(Cell::new(0));
        let requests = asks.clone();
        let seen = Seen::default();
        let table: Table = Box::new(move |want| {
            requests.set(requests.get() + 1);
            match want {
                Want::Cell => Some((String::from("vim"), held.booted())),
                Want::Container | Want::Named("cli") => Some((
                    String::from("stub"),
                    Stub::typing(
                        &seen,
                        "other plugin",
                        Box::new(|ctx, region, _| region.backs(ctx)),
                    ),
                )),
                Want::Named(_) => None,
            }
        });
        let mut tui =
            opened(&host, table, Clip::none(), "", file, None).unwrap();
        tui.frame(80, 24).unwrap();
        let scene = Self { rig, host, editor, tui, asks };
        let initial = scene.draft("0");
        let source = ops::lookup(&scene.host.own(), initial, "source");
        if let Some(file) =
            file.filter(|file| scene.rig.dir().join(file).is_file())
        {
            let held = ops::bytes(&scene.host.own(), source.unwrap()).unwrap();
            let got: Rd = reovim_sdk::decode(&held).unwrap();
            assert_eq!(got, scene.rd(&format!("/module/fs/root/{file}")));
        } else {
            let missing = matches!(source, Err(Error::Gone | Error::Invalid));
            assert!(missing, "a draft over nothing: {source:?}");
        }
        scene
    }

    fn go(&mut self, keys: &str) -> Step {
        typed(&self.host, &mut self.tui, keys)
    }

    fn rd(&self, path: &str) -> Rd {
        cell::resolve(&self.host.own(), ROOT, path).unwrap()
    }

    fn draft(&self, name: &str) -> Rd {
        let rd = self.rd(&format!("/self/dev/buffers/{name}"));
        assert_eq!(
            ops::info(&self.host.own(), rd).unwrap().name.as_deref(),
            Some(name)
        );
        rd
    }

    fn preload(&self, name: &str) -> Rd {
        let source = self.rd(&format!("/module/fs/root/{name}"));
        let ctx = self.host.own();
        let draft = drafted(&ctx, Some(source)).unwrap();
        let child = ops::lookup(&ctx, draft, "source").unwrap();
        let got: Rd =
            reovim_sdk::decode(&ops::bytes(&ctx, child).unwrap()).unwrap();
        assert_eq!(got, source);
        draft
    }

    fn server(&self, file: &str) -> Vec<u8> {
        let mut observer = self.rig.client();
        let source =
            observer.resolve(&format!("/module/fs/root/{file}")).unwrap();
        let buffer =
            observer.resolve(&format!("/module/text/{}", source.0)).unwrap();
        observer.read_all(buffer).unwrap()
    }

    fn modified(&self, draft: Rd, text: &[u8]) {
        let ctx = self.host.own();
        ops::put(&ctx, draft, text.to_vec()).unwrap();
        assert_eq!(ops::bytes(&ctx, draft).unwrap(), text);
        let bytes = ops::call_by_name(&ctx, draft, "tree", Vec::new()).unwrap();
        let tree: history::Tree = reovim_sdk::decode(&bytes).unwrap();
        assert_ne!(tree.head, tree.published);
    }

    fn scratch(&mut self) {
        let ctx = self.host.own();
        Region::of(&ctx).unwrap().opens(&ctx, NONE, "").unwrap();
        self.tui.tick().unwrap();
        assert!(status(&mut self.tui).starts_with("[No Name]"));
    }
}

#[test]
fn b_takes_a_buffer_by_its_name_in_the_tree() {
    let mut s = Scene::new("buffers-names", Some("a"));
    s.go(":e b<CR>:b 0<CR>");
    assert_eq!(lines(&mut s.tui)[..2], ["abc", "def"]);
    s.go(":b 7<CR>");
    assert_eq!(said(&mut s.tui), "E86: Buffer 7 does not exist");
    s.go(":b #<CR>");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
}

#[test]
fn ctrl_6_is_ctrl_caret() {
    let mut s = Scene::new("buffers-control", Some("a"));
    s.go("jl:e b<CR>");
    s.tui.key(Key::Ctrl('6')).unwrap();
    assert_eq!(lines(&mut s.tui)[..2], ["abc", "def"]);
    assert_eq!(s.editor.position(), (1, 1));
}

#[test]
fn a_stay_left_for_the_cli_keeps_the_alternate() {
    let mut s = Scene::new("buffers-cli", Some("a"));
    s.go(":e b<CR>:cli<CR>");
    assert_eq!(said(&mut s.tui), "other plugin");
    s.go(" ");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    s.go("<C-^>");
    assert_eq!(lines(&mut s.tui)[..2], ["abc", "def"]);
}

#[test]
fn an_unsaved_buffer_is_left_and_found_as_it_was() {
    let mut s = Scene::new("buffers-hidden", Some("a"));
    s.go("x:e b<CR>");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    s.go(":e a<CR>");
    assert_eq!(lines(&mut s.tui)[..2], ["bc", "def"]);
    s.go("u");
    assert_eq!(lines(&mut s.tui)[..2], ["abc", "def"]);
}

#[test]
fn an_unsaved_buffer_over_nothing_keeps_e37() {
    let mut s = Scene::new("buffers-scratch-guard", None);
    s.go("ix<Esc>:e b<CR>");
    assert_eq!(said(&mut s.tui), E37);
    assert_eq!(lines(&mut s.tui)[..1], ["x"]);
}

#[test]
fn explore_is_refused_while_any_buffer_is_unsaved() {
    let mut s = Scene::new("buffers-explore-guard", Some("a"));
    s.go("x:explore<CR>");
    assert_eq!(said(&mut s.tui), E37);
    s.go(":w<CR>:e b<CR>x:e a<CR>:explore<CR>");
    assert_eq!(
        said(&mut s.tui),
        "E162: No write since last change for buffer \"b\""
    );
    assert_eq!(lines(&mut s.tui)[..2], ["bc", "def"]);
    s.go(":explore!<CR>");
    assert_eq!(said(&mut s.tui), "other plugin");
}

#[test]
fn a_buffer_over_nothing_is_never_the_alternate() {
    let mut s = Scene::new("buffers-scratch-alt", Some("a"));
    s.go(":e b<CR>:e nofile<CR>");
    assert!(!s.rig.dir().join("nofile").exists());
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    s.go("<C-^>");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    s.go("<C-^>");
    assert_eq!(said(&mut s.tui), "E23: No alternate file");
}

#[test]
fn a_switch_onto_its_own_buffer_answers_nothing() {
    let mut s = Scene::new("buffers-same", Some("a"));
    s.go(":e b<CR>jlma");
    let before = s.asks.get();
    let jumps = cat(&s.host, "jumps");
    s.go(":b 1<CR>:e b<CR>");
    assert_eq!(s.asks.get(), before, "no new region selection");
    assert_eq!(cat(&s.host, "jumps"), jumps);
    assert_eq!(s.editor.position(), (1, 1));
}

#[test]
fn q_with_another_buffer_unsaved_says_e162_and_goes_there() {
    for quit in [":q", ":q!", ":x", ":wq", "ZZ"] {
        let mut s = Scene::new(&format!("buffers-quit-{quit}"), Some("a"));
        s.go("x:e b<CR>");
        assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
        let keys =
            if quit == "ZZ" { quit.to_string() } else { format!("{quit}<CR>") };
        assert_ne!(s.go(&keys), Step::Quit(0));
        assert_eq!(lines(&mut s.tui)[..2], ["bc", "def"]);
        assert_eq!(
            said(&mut s.tui),
            "E162: No write since last change for buffer \"a\""
        );
    }
}

#[test]
fn wqa_writes_every_buffer_and_ends_a_last_line() {
    let mut s = Scene::new("buffers-write-all", Some("a"));
    let other = s.preload("b");
    s.modified(other, b"written without newline");
    s.go("x");
    assert_eq!(s.go(":wqa<CR>"), Step::Quit(0));
    assert_eq!(s.rig.disk("a"), b"bc\ndef\n");
    assert_eq!(s.rig.disk("b"), b"written without newline\n");
}

#[test]
fn bd_closes_the_rd_and_the_list_is_one_shorter() {
    let mut s = Scene::new("buffers-close", Some("a"));
    let a = s.draft("0");
    let b = s.preload("b");
    s.go(":bd 7<CR>");
    assert_eq!(said(&mut s.tui), "E516: No buffers were deleted");
    assert!(ops::info(&s.host.own(), a).is_ok());
    s.go(":bd<CR>");
    s.tui.tick().unwrap();
    assert_eq!(ops::info(&s.host.own(), a), Err(Error::Invalid));
    assert!(ops::info(&s.host.own(), b).is_ok());
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
}

#[test]
fn bd_of_an_unsaved_buffer_is_e89_and_bang_closes_it() {
    let mut s = Scene::new("buffers-close-dirty", Some("a"));
    let a = s.draft("0");
    s.go("x:bd<CR>");
    assert_eq!(
        said(&mut s.tui),
        "E89: No write since last change for buffer 0 \
             (add ! to override)"
    );
    s.go(":e b<CR>:bd 0<CR>");
    assert_eq!(
        said(&mut s.tui),
        "E89: No write since last change for buffer 0 \
             (add ! to override)"
    );
    s.go(":bd! 0<CR>");
    assert_eq!(ops::info(&s.host.own(), a), Err(Error::Invalid));
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    let b = s.draft("1");
    s.go("x:bd!<CR>");
    s.tui.tick().unwrap();
    assert_eq!(ops::info(&s.host.own(), b), Err(Error::Invalid));
    assert_eq!(lines(&mut s.tui)[..1], [""]);
}

#[test]
fn bd_of_the_last_buffer_leaves_a_vim_over_nothing() {
    let mut s = Scene::new("buffers-close-last", Some("a"));
    let a = s.draft("0");
    s.go(":bd<CR>");
    s.tui.tick().unwrap();
    assert_eq!(ops::info(&s.host.own(), a), Err(Error::Invalid));
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    assert!(status(&mut s.tui).starts_with("[No Name]"));
    s.go("ix<Esc>");
    assert_eq!(lines(&mut s.tui)[..1], ["x"]);
}

#[test]
fn bd_drops_the_place_and_the_jumps_of_what_it_closed() {
    let mut s = Scene::new("buffers-forget", Some("a"));
    s.go(":e b<CR>jlma");
    let b = s.draft("1");
    assert_eq!(b, s.preload("b"));
    assert!(cat(&s.host, "marks").lines().any(|row| row == "a 2 1"));
    s.go(":e c<CR>");
    assert!(cat(&s.host, "jumps").lines().any(|row| row.ends_with("/b")));
    s.go(":bd 1<CR>");
    assert_eq!(ops::info(&s.host.own(), b), Err(Error::Invalid));
    assert!(!cat(&s.host, "jumps").lines().any(|row| row.ends_with("/b")));
    s.go("<C-^>");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    assert_eq!(s.editor.position(), (0, 0));
    assert!(!cat(&s.host, "marks").lines().any(|row| row.starts_with("a ")));
    s.go("jlma");
    assert!(cat(&s.host, "marks").lines().any(|row| row == "a 2 1"));
    s.go(":bd<CR>");
    s.tui.tick().unwrap();
    assert_eq!(lines(&mut s.tui)[..2], ["mno", "pqr"]);
    assert!(!cat(&s.host, "jumps").lines().any(|row| row.ends_with("/b")));
    s.go("<C-^>");
    assert_eq!(lines(&mut s.tui)[..2], ["ghi", "jkl"]);
    assert_eq!(s.editor.position(), (0, 0));
    assert!(!cat(&s.host, "marks").lines().any(|row| row.starts_with("a ")));
}

#[test]
fn bd_bang_of_a_stale_draft_closes_it() {
    let mut s = Scene::new("buffers-close-stale", Some("a"));
    let a = s.draft("0");
    s.go("A!");
    let peer_host = s.rig.utilities();
    let mut peer = opened(
        &peer_host,
        common::one(Editor::new()),
        Clip::none(),
        "",
        Some("a"),
        None,
    )
    .unwrap();
    typed(&peer_host, &mut peer, "Oremote<Esc>");
    assert_eq!(lines(&mut peer)[..3], ["remote", "abc", "def"]);
    assert_eq!(s.server("a"), b"remote\nabc\ndef\n");
    s.go("<Esc>");
    assert_eq!(said(&mut s.tui), W12);
    assert_eq!(lines(&mut s.tui)[..2], ["abc!", "def"]);
    s.go(":bd<CR>");
    assert_eq!(
        said(&mut s.tui),
        "E89: No write since last change for buffer 0 \
             (add ! to override)"
    );
    s.go(":bd!<CR>");
    s.tui.tick().unwrap();
    assert_eq!(ops::info(&s.host.own(), a), Err(Error::Invalid));
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    assert_eq!(lines(&mut peer)[..3], ["remote", "abc", "def"]);
}

#[test]
fn buffers_lists_a_line_per_buffer_in_the_output_window() {
    let mut s = Scene::new("buffers-list", Some("a"));
    s.go(":e b<CR>x:buffers<CR>");
    assert_eq!(
        s.editor.text().lines().collect::<Vec<_>>(),
        ["0 #  a", "1 %+ b"]
    );
    s.go("q");
    let ctx = s.host.own();
    assert_eq!(common::command(&ctx, "buffers", vec![]), "0 #  a\n1 %+ b\n");
}

#[test]
fn missing_edit_anchors_its_name_before_a_later_cd() {
    let mut s = Scene::new("buffers-missing-cwd", Some("a"));
    s.go(":cd sub<CR>:e draft<CR>");
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    assert!(!s.rig.dir().join("sub/draft").exists());
    s.go("ix<Esc>:cd ../elsewhere<CR>:w<CR>");
    assert_eq!(s.rig.disk("sub/draft"), b"x\n");
    assert!(!s.rig.dir().join("elsewhere/draft").exists());
}

#[test]
fn missing_edit_normalizes_absolute_dot_and_missing_parent_paths() {
    for (path, target) in [
        ("/absolute", "absolute"),
        ("sub/../relative", "relative"),
        ("sub/./missing/deep", "sub/missing/deep"),
    ] {
        let mut s = Scene::new("buffers-missing-normalized", Some("a"));
        s.go(&format!(":e {path}<CR>"));
        assert_eq!(lines(&mut s.tui)[..1], [""]);
        assert!(!s.rig.dir().join(target).exists());
        assert!(!s.rig.dir().join("sub/missing").exists());
        s.go("ix<Esc>:w<CR>");
        assert_eq!(s.rig.disk(target), b"x\n");
    }
}

#[test]
fn missing_edit_refuses_mirror_escape_alias_and_file_as_parent() {
    let mut s = Scene::new("buffers-invalid-missing", Some("a"));
    for path in ["../escape", "/../escape", "a/new", "rd:999999999/new"] {
        s.go(&format!(":e {path}<CR>"));
        assert_eq!(lines(&mut s.tui)[..2], ["abc", "def"]);
        assert!(status(&mut s.tui).starts_with("a  "));
        assert_ne!(said(&mut s.tui), "");
        assert!(!s.rig.dir().join("escape").exists());
        assert!(!s.rig.dir().join("rd:999999999").exists());
    }
}

#[test]
fn bd_closes_current_unnamed_and_named_missing_drafts() {
    for file in [None, Some("missing")] {
        let mut s = Scene::new("buffers-close-source-less", file);
        let draft = s.draft("0");
        assert!(matches!(
            ops::lookup(&s.host.own(), draft, "source"),
            Err(Error::Gone | Error::Invalid)
        ));
        s.go("ix<Esc>:bd<CR>");
        assert_eq!(
            said(&mut s.tui),
            "E89: No write since last change for buffer 0 \
             (add ! to override)"
        );
        s.go(":bd!<CR>");
        s.tui.tick().unwrap();
        assert_eq!(ops::info(&s.host.own(), draft), Err(Error::Invalid));
        assert_eq!(lines(&mut s.tui)[..1], [""]);
        assert!(!s.rig.dir().join("missing").exists());
        let new = s.draft("1");
        s.go(":bd<CR>");
        s.tui.tick().unwrap();
        assert_eq!(ops::info(&s.host.own(), new), Err(Error::Invalid));
        assert_eq!(lines(&mut s.tui)[..1], [""]);
    }
}

#[test]
fn write_all_skips_unchanged_unnamed_and_missing_targets() {
    for file in [None, Some("missing")] {
        let mut s = Scene::new("buffers-write-unchanged", file);
        s.go(":wall<CR>");
        assert_eq!(said(&mut s.tui), "");
        assert!(!s.rig.dir().join("missing").exists());
        assert_eq!(s.go(":wqa<CR>"), Step::Quit(0));
        assert!(!s.rig.dir().join("missing").exists());
    }
}

#[test]
fn write_all_saves_named_drafts_in_either_order_after_e141() {
    for named_first in [false, true] {
        let file = named_first.then_some("a");
        let mut s = Scene::new("buffers-write-mixed", file);
        let good = s.preload("a");
        s.modified(good, b"saved");
        if named_first {
            s.scratch();
        }
        s.go("ix<Esc>");
        let bad = if named_first { "1" } else { "0" };
        assert_ne!(s.go(":wqa<CR>"), Step::Quit(0));
        assert_eq!(
            said(&mut s.tui),
            format!("E141: No file name for buffer {bad}")
        );
        assert_eq!(s.rig.disk("a"), b"saved\n");
        assert_eq!(lines(&mut s.tui)[..1], ["x"]);
    }
}

#[test]
fn write_all_does_not_sweep_departed_scratch_drafts() {
    let mut s = Scene::new("buffers-write-hidden-scratch", None);
    let hidden = s.draft("0");
    s.go("ix<Esc>");
    s.scratch();
    let good = s.preload("b");
    s.modified(good, b"saved");
    s.go(":wall<CR>");
    assert_eq!(said(&mut s.tui), "written");
    assert_eq!(s.rig.disk("b"), b"saved\n");
    assert_eq!(ops::bytes(&s.host.own(), hidden).unwrap(), b"x");
}

#[test]
fn write_all_reports_its_own_stale_draft_and_continues() {
    let mut s = Scene::new("buffers-write-own-stale", Some("a"));
    let b = s.preload("b");
    s.modified(b, b"saved");
    s.go("A!");
    let peer_host = s.rig.utilities();
    let mut peer = opened(
        &peer_host,
        common::one(Editor::new()),
        Clip::none(),
        "",
        Some("a"),
        None,
    )
    .unwrap();
    typed(&peer_host, &mut peer, "Oremote<Esc>");
    assert_eq!(lines(&mut peer)[..3], ["remote", "abc", "def"]);
    assert_eq!(s.server("a"), b"remote\nabc\ndef\n");
    s.go("<Esc>");
    assert_eq!(said(&mut s.tui), W12);
    assert_eq!(lines(&mut s.tui)[..2], ["abc!", "def"]);
    assert_ne!(s.go(":wqa<CR>"), Step::Quit(0));
    assert!(said(&mut s.tui).starts_with("W12:"));
    assert_eq!(s.rig.disk("b"), b"saved\n");
    assert_eq!(s.rig.disk("a"), b"abc\ndef\n");
}

#[test]
fn write_all_reports_another_stale_draft_and_continues() {
    let mut s = Scene::new("buffers-write-other-stale", Some("a"));
    let b = s.preload("b");
    let c = s.preload("c");
    s.modified(b, b"pending");
    s.modified(c, b"saved");
    let peer_host = s.rig.utilities();
    let mut peer = opened(
        &peer_host,
        common::one(Editor::new()),
        Clip::none(),
        "",
        Some("b"),
        None,
    )
    .unwrap();
    typed(&peer_host, &mut peer, "A!<Esc>");
    assert_eq!(lines(&mut peer)[..2], ["ghi!", "jkl"]);
    assert_eq!(s.server("b"), b"ghi!\njkl\n");
    assert_eq!(ops::bytes(&s.host.own(), b).unwrap(), b"pending");
    s.go("x");
    let sequence = reovim_rig::save_state(&s.host).unwrap().sequence;
    assert_ne!(s.go(":wqa<CR>"), Step::Quit(0));
    let batch = reovim_rig::save_state(&s.host).unwrap();
    assert_eq!(batch.sequence, sequence + 1);
    assert_eq!(batch.phase, "failed");
    let warning = "W12: buffer 1 changed in another Client. :w! keeps mine, \
                   :e! takes theirs";
    assert_eq!(said(&mut s.tui), warning);
    s.go(":wa<CR>");
    assert_eq!(said(&mut s.tui), warning);
    assert_eq!(s.rig.disk("a"), b"bc\ndef\n");
    assert_eq!(s.rig.disk("c"), b"saved\n");
    assert_eq!(s.rig.disk("b"), b"ghi\njkl\n");
    s.go(":wa!<CR>");
    assert_eq!(s.rig.disk("b"), b"pending\n");
    assert_eq!(s.server("b"), b"pending\n");
}

#[test]
fn fixture_scratch_and_stale_drafts_have_the_required_lifecycle() {
    let mut s = Scene::new("buffers-fixture-proof", Some("a"));
    s.go("A!");
    let peer_host = s.rig.utilities();
    let mut peer = opened(
        &peer_host,
        common::one(Editor::new()),
        Clip::none(),
        "",
        Some("a"),
        None,
    )
    .unwrap();
    typed(&peer_host, &mut peer, "Oremote<Esc>");
    assert_eq!(lines(&mut peer)[..3], ["remote", "abc", "def"]);
    assert_eq!(s.server("a"), b"remote\nabc\ndef\n");
    s.go("<Esc>");
    assert_eq!(said(&mut s.tui), W12);
    assert_eq!(lines(&mut s.tui)[..2], ["abc!", "def"]);
    let mut observer = s.rig.client();
    let source = observer.resolve("/module/fs/root/a").unwrap();
    let buffer =
        observer.resolve(&format!("/module/text/{}", source.0)).unwrap();
    assert_eq!(observer.read_all(buffer).unwrap(), b"remote\nabc\ndef\n");
    s.scratch();
    let scratch = s.draft("1");
    assert!(matches!(
        ops::lookup(&s.host.own(), scratch, "source"),
        Err(Error::Gone | Error::Invalid)
    ));
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    s.go("ix<Esc>");
    assert_eq!(lines(&mut s.tui)[..1], ["x"]);
    assert_eq!(observer.read_all(buffer).unwrap(), b"remote\nabc\ndef\n");
}

#[test]
fn full_ask_fixture_matches_the_existing_declared_api() {
    let mut s = Scene::new("buffers-ask-fixture", Some("a"));
    let ctx = s.host.own();
    let region = Region::of(&ctx).unwrap();
    let target = s.rd("/self/dev/open");
    let ask = reovim_client_api::open::Ask {
        target: NONE,
        plugin: String::new(),
        name: String::from("sub/new"),
        line: 2,
        locator: String::new(),
    };
    ops::call_by_name(&ctx, target, "open", reovim_sdk::encode(&ask)).unwrap();
    s.tui.tick().unwrap();
    let delivered = region.ask(&ctx).unwrap();
    assert_eq!(delivered.target, NONE);
    assert_eq!(delivered.name, "sub/new");
    assert_eq!(delivered.line, 2);
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    assert!(!s.rig.dir().join("sub/new").exists());
}

#[test]
fn write_all_saves_a_changed_named_missing_current_draft() {
    let mut s = Scene::new("buffers-write-new-current", Some("missing"));
    assert!(!s.rig.dir().join("missing").exists());
    s.go("ix<Esc>");
    assert_eq!(s.go(":wqa<CR>"), Step::Quit(0));
    assert_eq!(s.rig.disk("missing"), b"x\n");
}

#[test]
fn a_source_less_insert_keeps_its_bytes_without_implicit_newline() {
    let mut s = Scene::new("buffers-scratch-bytes", None);
    let draft = s.draft("0");
    s.go("ix<Esc>");
    assert_eq!(ops::bytes(&s.host.own(), draft).unwrap(), b"x");
}

#[test]
fn repeated_leading_slashes_still_mean_the_mirror_root() {
    let mut s = Scene::new("buffers-repeated-root", Some("a"));
    s.go(":e //absolute<CR>");
    assert_eq!(lines(&mut s.tui)[..1], [""]);
    assert!(!s.rig.dir().join("absolute").exists());
    s.go("ix<Esc>:w<CR>");
    assert_eq!(s.rig.disk("absolute"), b"x\n");
}

#[test]
fn default_next_buffer_key_advances() {
    let mut s = Scene::new("buffers-default-next", Some("a"));
    s.preload("b");
    s.preload("c");
    s.go("]b");
    assert_eq!(lines(&mut s.tui)[0], "ghi");
}

#[test]
fn default_previous_buffer_key_wraps_back() {
    let mut s = Scene::new("buffers-default-previous", Some("a"));
    s.preload("b");
    s.preload("c");
    s.go("[b");
    assert_eq!(lines(&mut s.tui)[0], "mno");
}

#[test]
fn default_close_buffer_key_removes_the_draft() {
    let mut s = Scene::new("buffers-default-close", Some("a"));
    let a = s.draft("0");
    s.preload("b");
    s.go("<Space>bd");
    assert_eq!(ops::info(&s.host.own(), a), Err(Error::Invalid));
    assert_eq!(lines(&mut s.tui)[0], "ghi");
}

#[test]
fn default_quit_all_key_leaves_both_splits() {
    let mut s = Scene::new("buffers-default-quit", Some("a"));
    s.go(":split b<CR>");
    let screen = lines(&mut s.tui);
    assert!(screen.iter().any(|line| line.trim_end() == "abc"));
    assert!(screen.iter().any(|line| line.trim_end() == "ghi"));
    assert_eq!(s.go("<Space>qa"), Step::Quit(0));
}

#[test]
fn write_all_checks_the_file_behind_a_noncurrent_draft() {
    let mut s = Scene::new("guard-hidden", Some("a"));
    let hidden = s.preload("b");
    s.modified(hidden, b"edited\n");
    s.rig.file("b", b"outside\n");
    assert_ne!(s.go(":wqa<CR>"), Step::Quit(0));
    assert!(said(&mut s.tui).contains("changed since reading"));
    assert_eq!(s.rig.disk("b"), b"outside\n");
}

#[test]
fn write_all_names_refused_sources_and_saves_later_drafts() {
    for command in [":wa<CR>", ":wqa<CR>"] {
        let mut s = Scene::new("write-all-refused", Some("a"));
        let b = s.preload("b");
        let c = s.preload("c");
        s.go("iX<Esc>");
        s.modified(b, b"edit b");
        s.modified(c, b"edit c");
        s.rig.file("a", b"outside a\n");
        s.rig.file("b", b"outside b\n");
        assert_ne!(s.go(command), Step::Quit(0));
        assert_eq!(s.rig.disk("c"), b"edit c\n");
        assert_eq!(s.rig.disk("a"), b"outside a\n");
        assert_eq!(s.rig.disk("b"), b"outside b\n");
        let row = said(&mut s.tui);
        assert!(row.contains("\"b\"") && row.contains("changed"), "{row}");
        let ctx = s.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let messages = reovim_client_region::messages::parse(
            &ops::bytes(&ctx, rd).unwrap(),
        )
        .unwrap();
        assert_eq!(messages.last().unwrap().text, row);
        for file in ["a", "b"] {
            let warning =
                format!("\"{file}\" WARNING: The file has been changed");
            assert!(
                messages
                    .iter()
                    .any(|m| m.level == 3 && m.text.starts_with(&warning))
            );
        }
    }
}

#[test]
fn write_all_records_each_refusal_once() {
    let mut s = Scene::new("write-all-every-refusal", Some("a"));
    let b = s.preload("b");
    let c = s.preload("c");
    s.go("iX<Esc>");
    s.modified(b, b"edit b");
    s.modified(c, b"edit c");
    for file in ["a", "b", "c"] {
        s.rig.file(file, b"outside\n");
    }
    s.go(":wa<CR>");
    let ctx = s.host.own();
    let rd = s.rd("/self/vim/messages");
    let messages =
        reovim_client_region::messages::parse(&ops::bytes(&ctx, rd).unwrap())
            .unwrap();
    let refused: Vec<_> = messages
        .iter()
        .filter(|m| m.level == 3)
        .map(|m| m.text.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(refused, ["\"a\"", "\"b\"", "\"c\""]);
    assert!(said(&mut s.tui).contains("\"c\" WARNING"));
}

fn open_with_faulty_source(
    name: &str,
    fault: impl FnOnce(&std::path::Path),
    restore: impl FnOnce(&std::path::Path),
) {
    let mut s = Scene::new(name, Some("b"));
    s.rig.file("sub/file", b"held\n");
    let dir = s.rig.dir().to_owned();
    std::fs::hard_link(dir.join("sub/file"), dir.join("alias")).unwrap();
    s.go(":e sub/file<CR>");
    let held = s.draft("1");
    s.go("iX<Esc>:e! b<CR>");
    fault(&dir);
    s.go(":e c<CR>");
    let unrelated = s.editor.text();
    s.go(":e alias<CR>");
    let alias = s.editor.text();
    restore(&dir);
    assert_eq!(unrelated, "mno\npqr\n");
    assert_eq!(alias, "held\n");
    assert_eq!(ops::bytes(&s.host.own(), held).unwrap(), b"Xheld\n");
}

#[test]
fn an_alias_opens_past_an_inaccessible_loaded_directory() {
    use std::fs::{Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt as _;
    open_with_faulty_source(
        "alias-denied",
        |d| {
            set_permissions(d.join("sub"), Permissions::from_mode(0o000))
                .unwrap();
        },
        |d| {
            set_permissions(d.join("sub"), Permissions::from_mode(0o700))
                .unwrap();
        },
    );
}

#[test]
fn an_alias_opens_past_a_loaded_parent_replaced_with_a_file() {
    open_with_faulty_source(
        "alias-not-directory",
        |d| {
            std::fs::rename(d.join("sub"), d.join("old")).unwrap();
            std::fs::write(d.join("sub"), b"file").unwrap();
        },
        |_| {},
    );
}

#[test]
fn an_alias_opens_past_a_loop_in_the_loaded_name() {
    open_with_faulty_source(
        "alias-loop",
        |d| {
            let file = d.join("sub/file");
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink("file", file).unwrap();
        },
        |_| {},
    );
}

#[test]
fn a_special_loaded_source_allows_opens_and_refuses_named_writes() {
    let mut s = Scene::new("buffers-loaded-special", Some("a"));
    let file = s.rd("/module/fs/root/a");
    let path = s.rig.dir().join("a");
    s.go(":e b<CR>");
    std::fs::remove_file(&path).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(path).unwrap();
    let ctx = s.host.own();
    let bytes = ops::call_by_name(&ctx, file, "inspect", vec![]).unwrap();
    assert_eq!(
        reovim_sdk::decode(&bytes),
        Ok(reovim_fs_api::entry::Entry::Special)
    );
    s.go(":e c<CR>");
    assert_eq!(s.editor.text(), "mno\npqr\n");
    s.go(":w! a<CR>");
    assert!(
        said(&mut s.tui).ends_with("E212: Can't open file for writing: Busy")
    );
}

#[test]
fn leaving_visits_changed_buffers_in_order_without_writing() {
    for quit in [":quit!<CR>", "ZQ", "gQ"] {
        let mut s = Scene::new("leave-changed", Some("a"));
        s.go(":bind gQ q!<CR>x:e b<CR>x:e c<CR>x");
        s.go(":q<CR>");
        assert_eq!(said(&mut s.tui), E37);
        s.go(quit);
        assert_eq!(lines(&mut s.tui)[0], "bc", "{quit} {}", s.editor.message());
        s.go(quit);
        assert_eq!(lines(&mut s.tui)[0], "hi");
        assert_eq!(s.go(quit), Step::Quit(0));
        assert_eq!(s.rig.disk("a"), b"abc\ndef\n");
        assert_eq!(s.rig.disk("b"), b"ghi\njkl\n");
        assert_eq!(s.rig.disk("c"), b"mno\npqr\n");
    }
}

#[test]
fn leaving_after_write_reports_the_hidden_change_once() {
    for quit in [":x<CR>", ":exi<CR>", ":wq<CR>", ":wq!<CR>", "ZZ"] {
        let mut s = Scene::new("leave-write", Some("a"));
        let notices = reovim_plugin_notifications::boot();
        s.host.load("notifications", notices.module, notices.drivers).unwrap();
        s.go("x:e b<CR>x");
        s.go(quit);
        let message = "E162: No write since last change for buffer \"a\"";
        assert_eq!(status(&mut s.tui), message);
        let rd = s.rd("/self/notifications/history");
        let history = ops::bytes(&s.host.own(), rd).unwrap();
        let history = String::from_utf8(history).unwrap();
        let mut errors = history.lines().filter(|l| l.contains("E162"));
        assert_eq!(errors.next().unwrap(), format!("vim [err] {message}"));
        assert_eq!(errors.next(), None, "{history}");
        assert_eq!(s.rig.disk("b"), b"hi\njkl\n");
        assert_eq!(s.go(":q!<CR>"), Step::Quit(0));
    }
}

#[test]
fn leaving_aliases_write_the_right_files() {
    let mut s = Scene::new("leave-all", Some("a"));
    s.go("x:e b<CR>x");
    assert_eq!(s.go(":xall<CR>"), Step::Quit(0));
    assert_eq!(s.rig.disk("a"), b"bc\ndef\n");
    assert_eq!(s.rig.disk("b"), b"hi\njkl\n");
}

#[test]
fn leaving_shell_escapes_unexecuted() {
    let mut s = Scene::new("leave-shell", Some("a"));
    for line in [":!q<CR>", ":!quit<CR>", ":! write | quit<CR>", ":%!x<CR>"] {
        assert_ne!(s.go(line), Step::Quit(0));
        assert_eq!(
            said(&mut s.tui),
            "E319: Sorry, the command is not available in this version"
        );
    }
}

#[test]
fn leaving_retires_the_abandoned_draft_before_write_all() {
    let mut s = Scene::new("leave-retire", Some("a"));
    s.go("x:e b<CR>x");
    let old = s.tui.over().unwrap();
    s.go(":q!<CR>");
    assert_eq!(lines(&mut s.tui)[0], "bc");
    assert_eq!(ops::info(&s.host.own(), old), Err(Error::Invalid));
    assert_eq!(s.go(":wqa<CR>"), Step::Quit(0));
    assert_eq!(s.rig.disk("a"), b"bc\ndef\n");
    assert_eq!(s.rig.disk("b"), b"ghi\njkl\n");
}

#[test]
fn leaving_rejects_trailing_text_before_execution() {
    let mut s = Scene::new("leave-trailing", Some("a"));
    for command in ["q!", "qa", "xa", "wqa", "cq", "only", "hide", "close"] {
        s.go(&format!(":{command} extra<CR>"));
        assert_eq!(said(&mut s.tui), "E488: Trailing characters");
    }
}

#[test]
fn leaving_keeps_a_clean_buffer_listed() {
    for keys in ["x:e b<CR>", ":vs b<CR>"] {
        let mut s = Scene::new("leave-clean", Some("a"));
        s.go(keys);
        let clean = s.tui.over();
        s.go(":q!<CR>");
        assert_ne!(s.tui.over(), clean);
        s.go(":bn<CR>");
        assert_eq!(s.tui.over(), clean, "{keys}");
    }
}
