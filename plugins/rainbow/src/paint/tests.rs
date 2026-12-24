use super::*;
use alloc::{boxed::Box, vec};
use core::cell::{Cell, RefCell};
use reovim_client::dev::{Clip, Table};
use reovim_kernel_interface::{
    Decl, DriverId, Flags, Kind, Op, Out, Outcome, Reply, Token,
};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened};

#[path = "../../tests/common/mod.rs"]
mod common;

/// Observe the Plugin's own syntax calls, including exact node queries.
struct Observed<'a> {
    inner: &'a dyn Calls,
    methods: RefCell<Vec<u16>>,
    deny: Cell<bool>,
    provisional: Cell<bool>,
    reads: RefCell<Vec<(u64, u32)>>,
}

impl Calls for Observed<'_> {
    fn register(
        &self,
        d: DriverId,
        p: Rd,
        n: Option<&str>,
    ) -> Result<Rd, Error> {
        self.inner.register(d, p, n)
    }
    fn name(&self, r: Rd, n: Option<&str>) -> Result<(), Error> {
        self.inner.name(r, n)
    }
    fn report(&self, r: Rd, f: Flags, a: &[Decl]) -> Result<(), Error> {
        self.inner.report(r, f, a)
    }
    fn unregister(&self, r: Rd) -> Result<(), Error> {
        self.inner.unregister(r)
    }
    fn changed(&self, r: Rd, k: Kind) -> Result<(), Error> {
        self.inner.changed(r, k)
    }
    fn done(&self, t: Token, o: Outcome) -> Result<(), Error> {
        self.inner.done(t, o)
    }
    fn open(&self, r: Rd, rights: Rights) -> Result<Handle, Error> {
        self.inner.open(r, rights)
    }
    fn submit(&self, op: Op) -> Reply<Out> {
        if let Op::Read { at, len, .. } = &op {
            self.reads.borrow_mut().push((*at, *len));
        }
        let method = match &op {
            Op::Call { api, method, .. } if *api == view::hash() => *method,
            _ => return self.inner.submit(op),
        };
        observed(self, method).unwrap_or_else(|| self.inner.submit(op))
    }
}

fn observed(calls: &Observed<'_>, method: u16) -> Option<Reply<Out>> {
    assert!(!calls.deny.get(), "cached read queried syntax");
    calls.methods.borrow_mut().push(method);
    if method == 0 && calls.provisional.get() {
        let answer =
            view::Tokens { generation: 99, items: Vec::new(), settled: false };
        return Some(Reply::ok(Out::Bytes(reovim_sdk::encode(&answer))));
    }
    None
}

#[test]
fn retheme_and_cursor_changes_reuse_tokens_and_exact_seed() {
    use reovim_client_api::{NONE, chrome::theme, windows::windows};
    use reovim_sdk::look;
    let name = concat!(
        "paint::tests::",
        "retheme_and_cursor_changes_reuse_tokens_and_exact_seed"
    );
    if common::parent(name) {
        return;
    }
    let rig = Rig::new("rainbow-cache");
    rig.file("one.json", b"{\"a\": [1]}\n");
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let (name, module) =
        reovim_kernel_abi::load_with_jobs(&path, None).unwrap();
    rig.load(&name, module).unwrap();
    let host = rig.utilities();
    let editor = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("one.json"), None).unwrap();
    frame(&mut tui);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut facts =
        windows::Call(&mut (&ctx as &dyn Calls), h).facts(NONE).unwrap();
    ops::close(&ctx, h).unwrap();
    let window = cell::resolve(&ctx, ROOT, "/self/dev/windows/0").unwrap();
    let range = looks::Range { from: 0, to: 11, window };
    let observed = Observed {
        inner: &ctx,
        methods: RefCell::new(Vec::new()),
        deny: Cell::new(false),
        provisional: Cell::new(false),
        reads: RefCell::new(Vec::new()),
    };
    let mut state = State::default();
    let mut before = None;
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        let answer = state.read(&observed, facts.clone(), &range).unwrap();
        if answer.settled {
            before = Some(answer);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let before = before.expect("settled syntax");
    assert_eq!(before.items[0].style, reovim_sdk::sgr::RAINBOW1);
    assert!(observed.methods.borrow().contains(&0));
    assert_eq!(
        observed.methods.borrow().iter().filter(|m| **m == 1).count(),
        1
    );
    observed.deny.set(true);
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/theme").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    theme::Call(&mut (&ctx as &dyn Calls), h)
        .set(theme::Theme {
            name: "cache".into(),
            captures: Vec::new(),
            meanings: vec![theme::Entry {
                name: "rainbow1".into(),
                style: look::BOLD,
            }],
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    facts.cursor = 5;
    facts.focused = false;
    assert_eq!(state.read(&observed, facts.clone(), &range).unwrap(), before);
    observed.deny.set(false);
    observed.provisional.set(true);
    facts.segments[0].to -= 1;
    let pending = state.read(&observed, facts.clone(), &range).unwrap();
    assert_eq!(pending.items, before.items);
    assert!(!pending.settled);
    facts.generation += 1;
    let changed = state.read(&observed, facts, &range).unwrap();
    assert_eq!(changed.items, Vec::new());
    assert!(!changed.settled);
}

#[test]
fn grouped_reads_keep_uncaptured_punctuation_plain_and_stop_at_the_bound() {
    let rig = Rig::new("rainbow-read-groups");
    rig.file("bytes", b"([x])");
    let host = rig.utilities();
    let ctx = host.own();
    let source = cell::resolve(&ctx, ROOT, "/module/fs/root/bytes").unwrap();
    let h = ctx.open(source, Rights::READ).unwrap();
    let observed = Observed {
        inner: &ctx,
        methods: RefCell::new(Vec::new()),
        deny: Cell::new(false),
        provisional: Cell::new(false),
        reads: RefCell::new(Vec::new()),
    };
    let captures = [0, 4].map(|at| view::Capture {
        at,
        len: 1,
        kind: "punctuation.bracket".into(),
        priority: 100,
    });
    let (tokens, bounded) =
        brackets(&observed, h, 0, 5, &captures, 512).unwrap();
    assert_eq!(tokens, [(0, b'('), (4, b')')]);
    assert!(!bounded);
    assert_eq!(*observed.reads.borrow(), [(0, 5)]);
    observed.reads.borrow_mut().clear();
    let (tokens, bounded) = brackets(&observed, h, 0, 5, &captures, 1).unwrap();
    assert_eq!(tokens, [(0, b'(')]);
    assert!(bounded);
    assert_eq!(*observed.reads.borrow(), [(0, 1)]);
    ops::close(&ctx, h).unwrap();
}
