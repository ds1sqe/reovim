//! The public draft feeder fences fake exact answers and provisional paint.
use super::*;
use reovim_kernel_interface::{Booted, Driver, Hash, Reply};
use reovim_syntax_api::view;
use std::cell::{Cell, RefCell};
use std::ops::Range;

const TEXT: &str = "fn first() {\n  body();\n}\nfn second() {\n  other();\n}\n";

#[derive(Clone)]
enum Answer {
    Ready(Vec<Range<u64>>),
    Error(Error),
    Old,
}

struct Fake {
    inner: Rc<dyn Driver>,
    answer: Rc<RefCell<Answer>>,
    calls: Rc<Cell<usize>>,
}

impl Driver for Fake {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.inner.open(ctx, rd, rights)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let reply = self.inner.call(ctx, h, api, method, input);
        if api != view::hash() {
            return reply;
        }
        if method == 5 {
            self.calls.set(self.calls.get() + 1);
            return self.folds(reply);
        }
        if method == 0
            && matches!(*self.answer.borrow(), Answer::Error(Error::Busy))
        {
            return provisional(reply);
        }
        reply
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.inner.close(ctx, h)
    }

    fn watch(&self, ctx: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        self.inner.watch(ctx, rd, on)
    }
}

impl Fake {
    fn folds(&self, reply: Reply<Vec<u8>>) -> Reply<Vec<u8>> {
        let Reply::Ready(Ok(bytes)) = reply else { return reply };
        let mut folds: view::Folds = decode(&bytes).unwrap();
        match &*self.answer.borrow() {
            Answer::Error(error) => return Reply::err(*error),
            Answer::Old => folds.generation += 1,
            Answer::Ready(ranges) => {
                folds.items = ranges
                    .iter()
                    .map(|r| view::Fold { at: r.start, len: r.end - r.start })
                    .collect();
            }
        }
        Reply::ok(reovim_sdk::encode(&folds))
    }
}

fn provisional(reply: Reply<Vec<u8>>) -> Reply<Vec<u8>> {
    let Reply::Ready(Ok(bytes)) = reply else { return reply };
    let mut tokens: view::Tokens = decode(&bytes).unwrap();
    tokens.settled = false;
    Reply::ok(reovim_sdk::encode(&tokens))
}

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
    answer: Rc<RefCell<Answer>>,
    calls: Rc<Cell<usize>>,
}

impl Scene {
    fn new(name: &str, answer: Answer) -> Self {
        let rig = Rig::new(name);
        rig.file("one.rs", TEXT.as_bytes());
        rig.file("other", b"other source\n");
        let source = reovim_rig::syntax::boot();
        let answer = Rc::new(RefCell::new(answer));
        let calls = Rc::new(Cell::new(0));
        let drivers = source
            .drivers
            .into_iter()
            .map(|inner| {
                Rc::new(Fake {
                    inner,
                    answer: answer.clone(),
                    calls: calls.clone(),
                }) as Rc<dyn Driver>
            })
            .collect();
        rig.load("syntax", Booted { module: source.module, drivers }).unwrap();
        let host = rig.utilities();
        let editor = Editor::new();
        let held = editor.clone();
        let table: dev::Table =
            Box::new(move |_| Some(("vim".into(), held.booted())));
        let tui =
            opened(&host, table, dev::Clip::none(), "", Some("one.rs"), None)
                .unwrap();
        Self { rig, host, editor, tui, answer, calls }
    }

    fn batch(&mut self, keys: &str) {
        batch(&self.host, &mut self.tui, keys);
    }
}

fn settled(scene: &mut Scene) {
    for _ in 0..128 {
        scene.tui.tick().unwrap();
        scene.tui.frame(80, 24).unwrap();
        if scene.editor.waiting() {
            continue;
        }
        scene.tui.tick().unwrap();
        scene.tui.frame(80, 24).unwrap();
        if !scene.editor.waiting() {
            return;
        }
    }
    panic!("syntax folds did not settle");
}

fn facts(text: &str) -> Answer {
    let second = text.find("fn second").unwrap() as u64;
    let first = text.find("fn first").unwrap() as u64;
    Answer::Ready(vec![first..second, second..text.len() as u64])
}

#[test]
fn busy_reads_are_pure_zr_admits_typing_and_zm_preserves_suffix_order() {
    let mut scene = Scene::new("syntax-fold-busy", Answer::Error(Error::Busy));
    frame(&mut scene.tui);
    scene.batch(":set fdm=syntax<CR>");
    assert!(scene.editor.waiting());
    let w = window(&scene.host, 0);
    let old = revision(&scene.host, w);
    let calls = scene.calls.get();
    assert_eq!(query(&scene.host, w, &old, 0, 0), Err(Error::Busy));
    assert_eq!(scene.calls.get(), calls);
    scene.batch("zRggA // typed");
    assert!(scene.editor.text().starts_with("fn first() { // typed\n"));
    assert!(scene.tui.frame(80, 24).unwrap().lines[0].contains("// typed"));
    scene.batch("<Esc>zMj");
    assert_eq!(scene.editor.position().0, 0);
    assert!(scene.editor.waiting());
    *scene.answer.borrow_mut() = facts(&scene.editor.text());
    settled(&mut scene);
    assert_eq!(scene.editor.position().0, 3);
    assert!(frame(&mut scene.tui).lines[0].contains("+--3 lines:"));
    assert_eq!(query(&scene.host, w, &old, 0, 0), Err(Error::Stale));
}

#[test]
fn pending_edits_reconcile_closed_headers_without_painting_them_open() {
    let mut scene = Scene::new("syntax-fold-edit", facts(TEXT));
    scene.batch(":set fdm=syntax<CR>");
    settled(&mut scene);
    scene.batch("zc");
    let shown = frame(&mut scene.tui);
    assert!(shown.lines[0].starts_with("+--3 lines:"));
    *scene.answer.borrow_mut() = Answer::Error(Error::Busy);
    scene.batch("O// before<Esc>");
    assert_eq!(scene.tui.frame(80, 24).unwrap().lines, shown.lines);
    let current = scene.editor.text();
    *scene.answer.borrow_mut() = facts(&current);
    settled(&mut scene);
    let shown = frame(&mut scene.tui);
    assert!(shown.lines[0].starts_with("// before"));
    assert!(shown.lines[1].starts_with("+--3 lines: fn first"));
    scene.batch(":w<CR>");
    reovim_rig::finish_write(&scene.host, &mut scene.tui);
    assert_eq!(scene.rig.disk("one.rs"), current.as_bytes());
}

#[test]
fn a_text_without_its_folds_is_shown_and_the_reason_said() {
    for (answer, reason) in [
        (
            Answer::Error(Error::Unsupported),
            "No syntax folds query for this language",
        ),
        (Answer::Old, "E: syntax folds changed; stale answer refused"),
        (Answer::Error(Error::NoSpace), "E: syntax fold limit exceeded"),
        (Answer::Error(Error::Denied), "E: syntax folds failed"),
    ] {
        let mut scene = Scene::new("syntax-fold-refused", answer);
        scene.batch(":set fdm=syntax<CR>");
        let w = window(&scene.host, 0);
        let request = revision(&scene.host, w);
        assert_eq!(query(&scene.host, w, &request, 0, 0), Ok(vec![]));
        assert_eq!(scene.editor.text(), TEXT);
        let frame = scene.tui.frame(80, 24).unwrap();
        assert!(frame.status.ends_with(reason), "{}", frame.status);
        assert!(TEXT.starts_with(frame.lines[0].trim_end()));
    }
}

#[test]
fn source_switch_and_escape_cancel_old_queued_fold_chains() {
    let mut scene =
        Scene::new("syntax-fold-cancel", Answer::Error(Error::Busy));
    scene.batch(":set fdm=syntax<CR>zcj<Esc>:edit other<CR>");
    scene.tui.tick().unwrap();
    frame(&mut scene.tui);
    assert_eq!(scene.editor.text(), "other source\n");
    *scene.answer.borrow_mut() = facts(TEXT);
    typed(&mut scene.tui, ":edit one.rs<CR>");
    settled(&mut scene);
    assert_eq!(scene.editor.position().0, 0);
    assert_eq!(scene.editor.text(), TEXT);
}
