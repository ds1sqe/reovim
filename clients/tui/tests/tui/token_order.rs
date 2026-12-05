//! Color producers consume the source pass instead of owning parse slices.

use super::*;
use reovim_syntax_api::view as syntax;
use std::cell::Cell;

type Events = Rc<RefCell<Vec<&'static str>>>;

struct Source {
    inner: Rc<dyn Driver>,
    events: Events,
    provisional: Cell<bool>,
}

impl Driver for Source {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.inner.open(ctx, rd, rights)
    }
    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.inner.close(ctx, h)
    }
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == syntax::hash() && method == 0 {
            self.events.borrow_mut().push("tokens");
        }
        let answer = self.inner.call(ctx, h, api, method, input);
        if api != syntax::hash() || method != 0 {
            return answer;
        }
        let Reply::Ready(Ok(bytes)) = answer else { return answer };
        let mut tokens: syntax::Tokens = decode(&bytes).unwrap();
        for capture in &mut tokens.items {
            capture.kind = "keyword".into();
        }
        if self.provisional.replace(false) {
            tokens.settled = false;
            tokens.items.clear();
        }
        Reply::ok(encode(&tokens))
    }
}

struct Colors {
    events: Events,
    reads: Rc<Cell<u64>>,
    draft: Cell<Rd>,
}

impl Module for Colors {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Colors {
    fn lookup(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Reply<Rd> {
        let result = || {
            let buffers = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
            self.draft.set(ops::lookup(ctx, buffers, name)?);
            let node = ctx.register(DriverId(0), home, Some(name))?;
            ctx.report(node, Flags::READ.union(Flags::CONTAINER), &[])?;
            let looks = ctx.register(DriverId(0), node, Some("looks"))?;
            ctx.report(looks, Flags::READ, &[looks::decl()])?;
            Ok(node)
        };
        result().into()
    }
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }
    fn call(
        &self,
        ctx: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != looks::hash() || method != 0 {
            return Reply::err(Error::Unsupported);
        }
        self.events.borrow_mut().push("colors");
        self.reads.set(self.reads.get() + 1);
        let rd = ops::lookup(ctx, self.draft.get(), "tokens").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let answer = syntax::Call(&mut &*ctx, h)
            .tokens(syntax::Range { from: 0, to: 8 })
            .unwrap();
        ops::close(ctx, h).unwrap();
        assert!(answer.settled);
        assert!(
            answer
                .items
                .iter()
                .any(|c| { c.at == 0 && c.len == 3 && c.kind == "keyword" })
        );
        Reply::ok(encode(&looks::Runs {
            settled: true,
            items: vec![looks::Look {
                from: 0,
                to: 3,
                style: GREEN,
                priority: 200,
                until: 0,
            }],
        }))
    }
}

#[test]
fn source_tokens_precede_color_looks_and_remain_available_for_drawing() {
    drawing(false);
}

#[test]
fn provisional_preload_does_not_hide_tokens_settled_by_color_collection() {
    drawing(true);
}

fn drawing(provisional: bool) {
    let rig = Rig::new(if provisional {
        "tokens-before-color-provisional"
    } else {
        "tokens-before-color-settled"
    });
    rig.file("one.rs", b"one two\n");
    let events = Events::default();
    let fixture = reovim_rig::syntax::boot();
    let source = Source {
        inner: fixture.drivers[0].clone(),
        events: events.clone(),
        provisional: Cell::new(provisional),
    };
    rig.load(
        "syntax",
        Booted { module: fixture.module, drivers: vec![Rc::new(source)] },
    )
    .unwrap();
    let (mut tui, stub, host) = hosted(&rig, Some("one.rs"));
    let ctx = host.own();
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let source = stub.started().target;
    let draft = reovim_client_api::buffers::Call(&mut (&ctx as &dyn Calls), h)
        .open(source)
        .unwrap();
    ops::close(&ctx, h).unwrap();
    stub.0.script.borrow_mut().shows = Some(draft);
    let reads = Rc::new(Cell::new(0));
    let colors = Rc::new(Colors {
        events: events.clone(),
        reads: reads.clone(),
        draft: Cell::new(NONE),
    });
    host.load("colors", colors.clone(), vec![colors]).unwrap();
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let frame = frame(&mut tui);
    let events = events.borrow();
    let tokens = events.iter().position(|item| *item == "tokens").unwrap();
    let colors = events.iter().position(|item| *item == "colors").unwrap();
    assert!(tokens < colors, "{events:?}");
    if provisional {
        assert_eq!(*events, ["tokens", "colors", "tokens"]);
    } else {
        assert_eq!(*events, ["tokens", "colors"]);
    }
    assert!(reads.get() > 0);
    let keyword = sgr::Theme::default().capture("keyword");
    assert_ne!(keyword, 0);
    assert!(
        frame.runs[0]
            .iter()
            .any(|r| { r.from == 4 && r.to == 7 && r.style == keyword }),
        "settled keyword missing from final frame: {:?}",
        frame.runs[0]
    );
    assert!(frame.runs[0].iter().any(|r| {
        r.from == 0
            && r.to == 3
            && r.style == reovim_sdk::look::over(keyword, sgr::look(GREEN))
    }));
}
