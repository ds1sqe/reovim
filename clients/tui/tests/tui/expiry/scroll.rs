//! Look replies are scoped to source bytes, not to old screen rows.

use super::*;

fn show(tui: &mut Tui, stub: &Stub, top: u64, cursor: u64) -> Frame {
    let mut shown = view(cursor, "");
    shown.top = top;
    press(tui, stub, Act::Show(shown)).unwrap();
    tui.frame(12, 4).unwrap()
}

fn markers() -> Vec<looks::Look> {
    [0, 3, 6].map(|at| looked(at, at + 1, sgr::MARKER, 20)).into()
}

fn sample(rig: &Rig) -> (Tui, Stub, Rc<Host>, Looks) {
    rig.file("note", b"#A\n#B\n#C\n#D\n#E\n#F\n");
    let (mut tui, stub, host) = scene(rig);
    let provider = looking(&host, stub.buffer());
    provider.serves(markers());
    let first = show(&mut tui, &stub, 0, 0);
    assert_eq!(first.lines[..3], ["#A", "B", "C"]);
    (tui, stub, host, provider)
}

#[test]
fn scrolling_keeps_known_markers_until_the_first_retry_without_input() {
    let rig = Rig::new("busy-scroll");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.refuses(Error::Busy);
    let next = show(&mut tui, &stub, 3, 3);
    assert_eq!(next.lines[..3], ["#B", "C", "#D"]);
    assert_eq!(tui.wait_ms(20).unwrap(), 8);
    assert_eq!(tui.wait_ms(1).unwrap(), 1);
    TIME.set(7_000_002);
    assert_eq!(tui.wait_ms(20).unwrap(), 1);
    TIME.set(8_000_001);
    assert_eq!(tui.wait_ms(20).unwrap(), 0);
    provider.serves(vec![
        looked(6, 7, sgr::MARKER, 20),
        looked(9, 10, sgr::MARKER, 20),
    ]);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let complete = tui.frame(12, 4).unwrap();
    assert_eq!(complete.lines[..3], ["#B", "C", "D"]);
    assert_eq!(tui.wait_ms(20).unwrap(), 20);
    assert_eq!(tui.tick().unwrap(), Step::Same);
}

#[test]
fn repeated_refusals_preserve_the_original_coverage_and_new_cursor() {
    let rig = Rig::new("busy-again");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.refuses(Error::Busy);
    provider.refuses(Error::Busy);
    let first = show(&mut tui, &stub, 3, 3);
    assert_eq!(first.lines[..2], ["#B", "C"]);
    let back = show(&mut tui, &stub, 0, 6);
    assert_eq!(back.lines[..3], ["A", "B", "#C"]);
    provider.serves(Vec::new());
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let cleared = tui.frame(12, 4).unwrap();
    assert_eq!(cleared.lines[..3], ["#A", "#B", "#C"]);
    provider.refuses(Error::Busy);
    let moved = show(&mut tui, &stub, 3, 3);
    assert_eq!(moved.lines[..2], ["#B", "#C"]);
}

#[test]
fn a_new_revision_or_size_cannot_reuse_hidden_bytes() {
    let rig = Rig::new("busy-changed");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.refuses(Error::Busy);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    provider.refuses(Error::Busy);
    assert_eq!(tui.frame(11, 4).unwrap().lines[1], "#B");
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    press(&mut tui, &stub, Act::Edit(3, 1, "!".into())).unwrap();
    provider.refuses(Error::Busy);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "!B");
}

#[test]
fn provisional_markers_spare_each_edit_until_the_answer_settles() {
    let rig = Rig::new("edited-markers");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.served.borrow_mut().unsettled = true;
    provider.refuses(Error::Busy);
    press(&mut tui, &stub, Act::Edit(3, 1, "!".into())).unwrap();
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "!B");
    for _ in 0..2 {
        assert_eq!(tui.tick().unwrap(), Step::Changed);
        let screen = tui.frame(12, 4).unwrap();
        assert_eq!(screen.lines[..3], ["#A", "!B", "C"]);
    }
    press(&mut tui, &stub, Act::Edit(9, 0, "界".into())).unwrap();
    provider.serves(vec![
        looked(3, 4, sgr::MARKER, 20),
        looked(6, 7, sgr::MARKER, 20),
        looked(9, 13, sgr::MARKER, 20),
        looked(15, 16, sgr::MARKER, 20),
    ]);
    let moved = tui.frame(12, 6).unwrap();
    assert_eq!(moved.lines[1..5], ["!B", "C", "界#D", "E"]);
    provider.served.borrow_mut().unsettled = false;
    provider.serves(vec![looked(6, 7, sgr::MARKER, 20)]);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "!B");
}

#[test]
fn a_split_then_a_join_spares_both_parts_and_shifts_later_looks() {
    let rig = Rig::new("marker-join");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.served.borrow_mut().unsettled = true;
    press(&mut tui, &stub, Act::Edit(4, 0, "\n".into())).unwrap();
    provider.serves(vec![
        looked(3, 4, sgr::MARKER, 20),
        looked(5, 6, sgr::MARKER, 20),
        looked(7, 8, sgr::MARKER, 20),
    ]);
    let split = tui.frame(12, 5).unwrap();
    assert_eq!(split.lines[..4], ["#A", "#", "B", "C"]);
    press(&mut tui, &stub, Act::Edit(4, 1, String::new())).unwrap();
    provider.serves(markers());
    let joined = tui.frame(12, 5).unwrap();
    assert_eq!(joined.lines[..4], ["#A", "#B", "C", "#D"]);
    press(&mut tui, &stub, Act::Edit(3, 1, String::new())).unwrap();
    provider.serves(vec![
        looked(3, 4, sgr::MARKER, 20),
        looked(5, 6, sgr::MARKER, 20),
    ]);
    assert_eq!(tui.frame(12, 5).unwrap().lines[..3], ["#A", "B", "C"]);
}

#[test]
fn only_continuations_can_reuse_unchanged_settled_runs() {
    let rig = Rig::new("busy-neighbour");
    let (mut tui, stub, host, provider) = sample(&rig);
    let second = loading(&host, "second", stub.buffer(), vec![looks::decl()]);
    second.served.borrow_mut().unsettled = true;
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let first = tui.frame(12, 4).unwrap();
    assert_eq!(first.lines[1], "B");
    let reads = provider.asked();
    assert_eq!(tui.wait_ms(20).unwrap(), 8);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    assert_eq!(provider.asked(), reads);
    show(&mut tui, &stub, 0, 0);
    assert!(provider.asked().len() > reads.len());

    let node = cell::resolve(
        &host.own(),
        ROOT,
        &format!("/self/looks-stub/{}/looks", provider.over),
    )
    .unwrap();
    host.calls(provider.module.unwrap())
        .changed(node, reovim_kernel_interface::Kind::Modify)
        .unwrap();
    provider.refuses(Error::Busy);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "#B");
    second.served.borrow_mut().unsettled = false;
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    assert_eq!(tui.wait_ms(20).unwrap(), 20);
}

#[test]
fn earlier_expiry_still_wins_and_a_refusal_cannot_revive_it() {
    let rig = Rig::new("busy-priority");
    let (mut tui, stub, host, provider) = sample(&rig);
    let other = loading(&host, "other", stub.buffer(), vec![looks::decl()]);
    other.serves(vec![looked(4, 5, sgr::GREEN, 2)]);
    let mut red = looked(4, 5, sgr::RED, 3);
    let until = 3_000_001;
    red.until = until;
    provider.serves(vec![red]);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let first = tui.frame(12, 4).unwrap();
    assert_eq!(first.runs[1], [drawn(1, 2, sgr::RED)]);
    provider.refuses(Error::Busy);
    provider.refuses(Error::Busy);
    let pending = show(&mut tui, &stub, 3, 6);
    assert_eq!(pending.runs[0], [drawn(1, 2, sgr::RED)]);
    assert_eq!(tui.wait_ms(20).unwrap(), 3);
    TIME.set(until);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let expired = tui.frame(12, 4).unwrap();
    assert_eq!(expired.runs[0], [drawn(1, 2, sgr::GREEN)]);
    assert_eq!(tui.wait_ms(20).unwrap(), 5);
    provider.refuses(Error::Busy);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let retried = tui.frame(12, 4).unwrap();
    assert_eq!(retried.runs[0], [drawn(1, 2, sgr::GREEN)]);
}

#[test]
fn a_full_provisional_reply_keeps_later_runs_and_reports_pressure_once() {
    let rig = Rig::new("split-run-pressure");
    let (mut tui, stub, host, provider) = sample(&rig);
    debugged(&host);
    let mut runs = vec![looked(0, 9, sgr::RED, 1); 4095];
    runs.push(looked(9, 10, sgr::MARKER, 20));
    provider.serves(runs);
    provider.served.borrow_mut().unsettled = true;
    press(&mut tui, &stub, Act::Edit(3, 1, "!".into())).unwrap();
    for _ in 0..2 {
        let pending = tui.frame(12, 5).unwrap();
        assert_eq!(pending.lines[3], "D");
        assert_eq!(pending.runs[1], Vec::new());
        assert_eq!(tui.wait_ms(20).unwrap(), 8);
        assert_eq!(tui.tick().unwrap(), Step::Changed);
    }
    let log = grumbles(&host);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, 7);
    assert!(log[0].1.ends_with("NoSpace"));
    provider.served.borrow_mut().unsettled = false;
    let ready = tui.frame(12, 5).unwrap();
    assert_eq!(ready.runs[1], [drawn(0, 3, sgr::RED)]);
    assert_eq!(ready.lines[3], "D");
    assert_eq!(tui.wait_ms(20).unwrap(), 20);
    assert_eq!(tui.tick().unwrap(), Step::Same);
}

#[test]
fn an_early_wake_can_retry_without_delaying_the_first_deadline() {
    let rig = Rig::new("early-wake");
    let (mut tui, _, _, provider) = sample(&rig);
    for _ in 0..2 {
        provider.refuses(Error::Busy);
        assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
        TIME.set(3_000_001);
        assert_eq!(tui.wait_ms(20).unwrap(), 5);
        assert_eq!(tui.tick().unwrap(), Step::Changed);
    }
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    assert_eq!(tui.wait_ms(20).unwrap(), 20);
}

#[test]
fn an_early_key_requeries_without_postponing_a_pending_reply() {
    let rig = Rig::new("early-key");
    let (mut tui, stub, _, provider) = sample(&rig);
    provider.refuses(Error::Busy);
    provider.refuses(Error::Busy);
    assert_eq!(tui.frame(12, 4).unwrap().lines[1], "B");
    let asked = provider.asked();
    TIME.set(3_000_001);
    assert_eq!(show(&mut tui, &stub, 3, 3).lines[1], "C");
    assert!(provider.asked().len() > asked.len());
    assert_eq!(tui.wait_ms(20).unwrap(), 5);
}

#[test]
fn a_changed_provider_discards_only_its_own_runs_on_a_tracked_draft() {
    use reovim_client_api::{buffers, draft};

    let rig = Rig::new("busy-tracked-draft");
    rig.file("note", b"#A\n#B\n#C\n#D\n");
    let (mut tui, stub, host) = scene(&rig);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let rd = buffers::Call(&mut ctx, h).open(stub.started().target).unwrap();
    ops::close(ctx, h).unwrap();
    let held = ctx.open(rd, Rights::READ).unwrap();
    let generation = draft::Call(&mut ctx, held).generation().unwrap();
    stub.0.script.borrow_mut().shows = Some(rd);
    let first = looking(&host, rd);
    let second = loading(&host, "second", rd, vec![looks::decl()]);
    first.serves(vec![looked(3, 4, sgr::MARKER, 20)]);
    second.serves(vec![looked(6, 7, sgr::MARKER, 20)]);
    let original = show(&mut tui, &stub, 0, 0);
    assert_eq!(original.lines[..3], ["#A", "B", "C"]);

    let name = format!("/self/second/{}/looks", second.over);
    let node = cell::resolve(ctx, ROOT, &name).unwrap();
    host.calls(second.module.unwrap())
        .changed(node, reovim_kernel_interface::Kind::Modify)
        .unwrap();
    first.refuses(Error::Busy);
    second.refuses(Error::Busy);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let pending = tui.frame(12, 4).unwrap();
    assert_eq!(draft::Call(&mut ctx, held).generation().unwrap(), generation);
    ops::close(ctx, held).unwrap();
    assert_eq!(pending.lines[..3], ["#A", "B", "#C"]);
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    assert_eq!(tui.frame(12, 4).unwrap().lines[..3], ["#A", "B", "C"]);
}
