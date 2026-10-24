use super::*;

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd) {
    sequence(rig, endpoint, source);
    snapshots(rig, endpoint);
    timing(rig, endpoint);
}

fn same_tree(rig: &Rig, endpoint: Rd, h: Handle, text: &str) {
    let fixture = Rc::new(Source::default());
    fixture.bytes.replace(text.as_bytes().to_vec());
    rig.kernel.load("fresh", fixture.clone(), vec![fixture.clone()]).unwrap();
    let fresh = view_handle(rig, endpoint, fixture.rd.get().unwrap());
    for at in 0..=text.len() as u64 {
        assert_eq!(
            nodes(rig, h, at).unwrap().items,
            nodes(rig, fresh, at).unwrap().items,
            "fresh parse differs at byte {at} of {text:?}"
        );
    }
    rig.close(fresh);
    assert_eq!(fixture.watches.get(), 0);
    rig.kernel.unload("fresh").unwrap();
}

fn sequence(rig: &Rig, endpoint: Rd, source: Rd) {
    let initial = "fn f() { let x = 1; }\n";
    replace(rig, source, "", initial);
    let live = view_handle(rig, endpoint, source);
    let overlay = view_handle(rig, endpoint, source);
    let mut generation = edit(rig, overlay, 1, 3, 1, "draft").unwrap();
    let mut draft = "fn draft() { let x = 1; }\n".to_owned();
    same_tree(rig, endpoint, overlay, &draft);
    // Each tuple is a visible byte replacement, including a full replacement.
    for (at, len, inserted) in [
        (20, 0, "2"),
        (20, 1, ""),
        (17, 1, "café"),
        (13, 0, "\n"),
        (18, 5, "变量"),
        (0, 32, "fn whole() { broken }\n"),
    ] {
        generation =
            edit(rig, overlay, generation, at as u64, len as u64, inserted)
                .unwrap();
        draft.replace_range(at..at + len, inserted);
        same_tree(rig, endpoint, overlay, &draft);
    }
    // Acknowledge the overlay, then exercise source insert/delete/replace.
    replace(rig, source, initial, &draft);
    assert_eq!(nodes(rig, overlay, 0).unwrap().generation, generation);
    let mut old = draft;
    for next in [
        "fn whole() { let café = 1; }\n",
        "fn whole() {\nlet café = 1;\n}\n",
        "fn whole() {\nlet cafè = 1;\n}\n",
        "fn whole() {\nlet cafĩ = 1;\n}\n",
        "fn whole() {\nlet café = 1;\n}\n",
        "fn whole() {\nlet 变量 = 2;\n}\n",
        "fn whole() {}",
        "",
        "// whole file\nfn other() {}\n",
    ] {
        replace(rig, source, &old, next);
        same_tree(rig, endpoint, live, next);
        same_tree(rig, endpoint, overlay, next);
        old = next.into();
    }
    let h = rig.open(source, Rights::WRITE);
    for method in [2, 3] {
        rig.call(h, history::hash(), method, vec![]).unwrap();
        let current = String::from_utf8(bytes(rig, source)).unwrap();
        same_tree(rig, endpoint, live, &current);
        same_tree(rig, endpoint, overlay, &current);
    }
    rig.close(h);
    rig.close(live);
    rig.close(overlay);
    replace(rig, source, &old, "");
}

fn snapshots(rig: &Rig, endpoint: Rd) {
    let source = Rc::new(Source::default());
    source.bytes.replace(b"fn stable() {}".to_vec());
    let id = rig
        .kernel
        .load("incremental", source.clone(), vec![source.clone()])
        .unwrap();
    let rd = source.rd.get().unwrap();
    source.changing.set(100);
    assert_eq!(opened(rig, endpoint, rd), Err(Error::Busy));
    assert_eq!(source.opens.get(), 0);
    assert_eq!(source.watches.get(), 0);
    source.changing.set(0);
    source.bytes.replace(b"fn stable() {}".to_vec());
    let a = view_handle(rig, endpoint, rd);
    let b = view_handle(rig, endpoint, rd);
    let before = nodes(rig, a, 3).unwrap();
    nodes(rig, b, 3).unwrap();
    let reads = source.reads.get();
    for _ in 0..4 {
        assert_eq!(nodes(rig, a, 3).unwrap(), before);
        nodes(rig, b, 3).unwrap();
    }
    assert_eq!(source.reads.get(), reads, "clean views perform no Read");
    let draft = "fn draft() {}";
    edit(rig, b, 1, 3, 6, "draft").unwrap();
    let calls = rig.kernel.calls(id);
    // Exceed the actual configured ring, losing the source Modify event.
    source.bytes.replace(b"fn newest() {}".to_vec());
    calls.changed(rd, Kind::Modify).unwrap();
    for _ in 0..=reovim_kernel_runtime::Limits::default().watch_ring {
        calls.changed(rd, Kind::Attrib).unwrap();
    }
    same_tree(rig, endpoint, a, "fn newest() {}");
    assert_eq!(nodes(rig, b, 0), Err(Error::Stale));
    rig.close(b);
    let b = view_handle(rig, endpoint, rd);
    edit(rig, b, 1, 3, 6, "draft").unwrap();
    for _ in 0..=reovim_kernel_runtime::Limits::default().watch_ring {
        calls.changed(rd, Kind::Attrib).unwrap();
    }
    same_tree(rig, endpoint, b, draft);
    assert_eq!(nodes(rig, b, 0).unwrap().generation, 2);
    // Mutate after the first chunk: bounded retries must preserve old state.
    source.bytes.replace(vec![b' '; 65537]);
    source.change_at.set(65536);
    source.changing.set(100);
    calls.changed(rd, Kind::Modify).unwrap();
    assert_eq!(rig.call(a, view::hash(), 1, encode(&0u64)), Err(Error::Busy));
    source.changing.set(0);
    source.bytes.replace(b"fn newest() {}".to_vec());
    calls.changed(rd, Kind::Modify).unwrap();
    assert_eq!(nodes(rig, a, 3).unwrap().generation, 2);
    // One raced snapshot is retried, then the stable new text is installed.
    source.bytes.replace(vec![b' '; 65537]);
    source.changing.set(1);
    calls.changed(rd, Kind::Modify).unwrap();
    let expected = format!("!{}", " ".repeat(65536));
    assert_eq!(nodes(rig, a, 0).unwrap().items[0].kind, "!");
    assert_eq!(bytes(rig, rd), expected.as_bytes()[..65536]);
    calls.unregister(rd).unwrap();
    assert_eq!(nodes(rig, a, 0), Err(Error::Gone));
    assert_eq!(nodes(rig, b, 0), Err(Error::Gone));
    rig.close(a);
    rig.close(b);
    assert_eq!(source.opens.get(), 0);
    assert_eq!(source.watches.get(), 0);
    rig.kernel.unload("incremental").unwrap();
}

fn timing(rig: &Rig, endpoint: Rd) {
    use std::time::Instant;

    let text = include_str!("../../../runtime/src/kernel.rs");
    let source = Rc::new(Source::default());
    source.bytes.replace(text.as_bytes().to_vec());
    let id = rig
        .kernel
        .load("timing", source.clone(), vec![source.clone()])
        .unwrap();
    let rd = source.rd.get().unwrap();
    let h = view_handle(rig, endpoint, rd);
    nodes(rig, h, 0).unwrap();
    for sample in 0..20 {
        let suffix = if sample % 2 == 0 { "// changed\n" } else { "" };
        let next = format!("{text}{suffix}");
        source.bytes.replace(next.as_bytes().to_vec());
        rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
        let start = Instant::now();
        let incremental = nodes(rig, h, 0).unwrap();
        let elapsed = start.elapsed();
        let start = Instant::now();
        let fresh = view_handle(rig, endpoint, rd);
        let parsed = nodes(rig, fresh, 0).unwrap();
        let full = start.elapsed();
        assert_eq!(incremental.items, parsed.items);
        rig.close(fresh);
        println!(
            "syntax_timing sample={sample} bytes={} incremental_ms={:.6} \
             fresh_ms={:.6}",
            next.len(),
            elapsed.as_secs_f64() * 1000.0,
            full.as_secs_f64() * 1000.0,
        );
    }
    rig.close(h);
    rig.kernel.unload("timing").unwrap();
}
