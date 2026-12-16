//! All timed look kinds expire together using only retained presentation.

use super::*;
use std::cell::Cell;

#[path = "expiry/scroll.rs"]
mod scroll;

thread_local! {
    static TIME: Cell<u64> = const { Cell::new(1) };
}

fn clock() -> u64 {
    TIME.get()
}

fn scene(rig: &Rig) -> (Tui, Stub, Rc<Host>) {
    TIME.set(1);
    let stub = Stub::default();
    let one = stub.clone();
    let table: Table = Box::new(move |_| Some(("stub".into(), one.booted())));
    let host = Rc::new(Host::over(rig.client(), clock));
    let dev = dev::boot(&host, table, Clip::none(), "", Some("note"), None, "")
        .unwrap();
    let option =
        cell::resolve(&host.own(), dev, "display/0/options/scrollbar").unwrap();
    ops::put(&host.own(), option, b"0\n".to_vec()).unwrap();
    (Tui::open(host.clone(), dev).unwrap(), stub, host)
}

#[test]
fn exact_cutoff_removes_all_kinds_without_provider_or_source_reads() {
    let rig = Rig::new("local-expiry");
    rig.file("note", b"abc\nnext\n");
    let (mut tui, stub, host) = scene(&rig);
    let provider = looking(&host, stub.buffer());
    let until = 150_000_001;
    let mut line = virtual_item(0, looks::Virtual::ABOVE, "above");
    line.until = until;
    let mut inline = virtual_item(1, looks::Virtual::COL, "H");
    inline.until = until;
    let timed = looks::Sign {
        line: 0,
        glyph: "H".into(),
        look: sgr::GREEN,
        priority: 20,
        until,
    };
    let kept =
        looks::Sign { glyph: "+".into(), priority: 10, until: 0, ..timed };
    {
        let mut served = provider.served.borrow_mut();
        served.looks = vec![looks::Look {
            from: 0,
            to: 3,
            style: sgr::RED,
            priority: 200,
            until,
        }];
        served.lines = vec![line, inline];
        served.signs = vec![timed, kept];
    }
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let first = tui.frame(12, 6).unwrap();
    assert!(first.lines[0].contains("above"));
    assert!(first.lines[1].starts_with("HaHbc"));
    assert_eq!(tui.wait_ms(1000).unwrap(), 150);
    TIME.set(until - 1);
    tui.tick().unwrap();
    let before = tui.frame(12, 6).unwrap();
    assert!(before.lines[1].starts_with("HaHbc"));
    assert_eq!(tui.wait_ms(1000).unwrap(), 1);
    let reads = provider.served.borrow().calls;
    let messages = host.wire().link().messages;
    TIME.set(until);
    assert_eq!(tui.wait_ms(1000).unwrap(), 0);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let after = tui.frame(12, 6).unwrap();
    assert!(after.lines[0].starts_with("+abc"));
    assert!(before.runs[1].iter().any(|run| run.style == sgr::look(sgr::RED)));
    assert!(after.runs[0].iter().all(|run| run.style != sgr::look(sgr::RED)));
    assert_eq!(after.cursor, (0, 1));
    assert_eq!(provider.served.borrow().calls, reads);
    assert_eq!(host.wire().link().messages, messages);
    assert_eq!(tui.wait_ms(1000).unwrap(), 1000);
    assert_eq!(ops::bytes(&host.own(), stub.buffer()).unwrap(), b"abc\nnext\n");
}

#[test]
fn window_scoped_virtuals_share_paint_and_screen_motion_queries() {
    use reovim_client_api::{chrome::rows, windows::pointer_rows};
    let rig = Rig::new("scoped-row-motion");
    rig.file("note", b"a\nb\nc\n");
    let (mut tui, stub, host) = scene(&rig);
    let provider = looking(&host, stub.buffer());
    let ctx = host.own();
    let window = cell::resolve(&ctx, ROOT, "/self/dev/windows/0").unwrap();
    {
        let mut served = provider.served.borrow_mut();
        served.scope = Some(window);
        served.lines = vec![virtual_item(0, looks::Virtual::BELOW, "extra")];
    }
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_eq!(tui.frame(12, 6).unwrap().lines[..3], ["a", "extra", "b"]);
    let layout = cell::resolve(&ctx, window, "layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let stamp = pointer_rows::Call(&mut calls, h).metrics().unwrap().stamp;
    let moved = rows::Call(&mut calls, h)
        .advance(rows::Move {
            over: stamp.over,
            head: stamp.head,
            at: 0,
            delta: 2,
            want: Vec::new(),
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(moved.cursor, 2);
}

#[test]
fn provider_modify_and_resize_invalidate_retained_expiry() {
    let rig = Rig::new("expiry-fences");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = scene(&rig);
    let provider = looking(&host, stub.buffer());
    provider.serves(vec![looks::Look {
        from: 0,
        to: 6,
        style: sgr::RED,
        priority: 200,
        until: 10,
    }]);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    tui.frame(12, 6).unwrap();
    let before = provider.served.borrow().calls;
    provider.serves(vec![looks::Look {
        from: 0,
        to: 6,
        style: sgr::GREEN,
        priority: 200,
        until: 20,
    }]);
    let ctx = host.own();
    let node = cell::resolve(
        &ctx,
        ROOT,
        &format!("/self/looks-stub/{}/looks", provider.over),
    )
    .unwrap();
    host.calls(provider.module.unwrap())
        .changed(node, reovim_kernel_interface::Kind::Modify)
        .unwrap();
    TIME.set(10);
    tui.tick().unwrap();
    let updated = tui.frame(12, 6).unwrap();
    assert!(
        updated.runs[0].iter().any(|run| run.style == sgr::look(sgr::GREEN))
    );
    assert!(provider.served.borrow().calls > before);
    let before_resize = provider.served.borrow().calls;
    TIME.set(20);
    tui.tick().unwrap();
    let resized = tui.frame(6, 6).unwrap();
    assert!(provider.served.borrow().calls > before_resize);
    assert!(
        resized.runs[0].iter().all(|run| run.style != sgr::look(sgr::GREEN))
    );
}

#[test]
fn expiry_preserves_a_pending_provider_continuation() {
    let rig = Rig::new("expiry-pending");
    rig.file("note", b"abc\n");
    let (mut tui, stub, host) = scene(&rig);
    let provider = looking(&host, stub.buffer());
    provider.serves(vec![looks::Look {
        from: 0,
        to: 3,
        style: sgr::RED,
        priority: 200,
        until: 10,
    }]);
    provider.served.borrow_mut().unsettled = true;
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    tui.frame(12, 6).unwrap();
    let before = provider.served.borrow().calls;
    TIME.set(10);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    tui.frame(12, 6).unwrap();
    assert_eq!(provider.served.borrow().calls, before);
    provider.served.borrow_mut().unsettled = false;
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    tui.frame(12, 6).unwrap();
    assert!(provider.served.borrow().calls > before);
    assert_eq!(tui.tick().unwrap(), Step::Same);
}
