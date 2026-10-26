//! Directory behavior through the same public Search and Fs providers.

use super::*;
use reovim_search_api::{
    BINARY, FAILED, NON_UTF8, directory, directory_progress,
};

fn root(sut: &Sut) -> Rd {
    cell::resolve(&sut.calls(), ROOT, "/module/fs/root").unwrap()
}

fn record(sut: &Sut, view: &View) -> directory_progress::Progress {
    let progress = ops::lookup(&sut.calls(), view.rd, "progress").unwrap();
    reovim_sdk::decode(&ops::bytes(&sut.calls(), progress).unwrap()).unwrap()
}

fn outcomes(sut: &Sut, view: &View) -> Vec<directory::Outcome> {
    let mut ctx = &sut.calls() as &dyn Calls;
    directory::Call(&mut ctx, view.h).outcomes(0).unwrap().items
}

fn named(sut: &Sut, found: &[search::Match]) -> Vec<(String, u64, u64)> {
    found
        .iter()
        .map(|m| {
            (
                ops::info(&sut.calls(), m.over).unwrap().name.unwrap(),
                m.at,
                m.len,
            )
        })
        .collect()
}

#[test]
fn walk_uses_nested_ignores_hidden_dfs_and_case_overrides() {
    let sut = Sut::with_budget("directory-ignore", 4);
    sut.source(".gitignore", b"drop\n*.tmp\n");
    sut.source(".hidden", b"NEEDLE\n");
    std::fs::create_dir_all(sut.rig.dir().join("a")).unwrap();
    std::fs::create_dir_all(sut.rig.dir().join("drop")).unwrap();
    sut.source("a/.ignore", b"skip\n!keep.tmp\n");
    sut.source("a/keep.tmp", b"needle\n");
    sut.source("a/skip", b"needle\n");
    sut.source("drop/no", b"needle\n");
    sut.source("z", b"Needle\n");
    let mut open = args(root(&sut), "needle", 0);
    open.ignorecase = true;
    open.smartcase = true;
    let view = sut.opened(open);
    let found = drained(&sut, view.matches);
    assert_eq!(
        named(&sut, &found),
        [
            (".hidden".into(), 0, 6),
            ("keep.tmp".into(), 0, 6),
            ("z".into(), 0, 6),
        ]
    );
    let first = record(&sut, &view);
    assert_eq!(first.matched, 3);
    assert_eq!(first.done, first.total);
    let mut seek = sought(view.rd, "Needle", 0);
    seek.ignorecase = true;
    seek.smartcase = true;
    sut.seek_call(seek).unwrap();
    assert_eq!(named(&sut, &drained(&sut, view.matches)), [("z".into(), 0, 6)]);
    sut.seek_call(sought(view.rd, "needle\\c", 0)).unwrap();
    assert_eq!(drained(&sut, view.matches).len(), 3);
    sut.seek_call(sought(view.rd, "Needle\\C", 0)).unwrap();
    assert_eq!(named(&sut, &drained(&sut, view.matches)), [("z".into(), 0, 6)]);
}

#[test]
fn mixed_files_skip_whole_invalid_files_and_continue_past_limits() {
    let sut = Sut::own_budget("directory-outcomes");
    sut.source("a-binary", b"needle\0\n");
    let mut invalid = b"needle\n".repeat(20_000);
    invalid.push(0xff);
    sut.source("b-invalid", &invalid);
    sut.source("c-long", &vec![b'x'; (1 << 20) + 1]);
    sut.source("d-good", b"needle\n");
    let mut late = vec![b'x'; 8192];
    late.extend_from_slice(b"\0needle\n");
    sut.source("e-late-nul", &late);
    let view = sut.opened(args(root(&sut), "needle", 0));
    let found = drained(&sut, view.matches);
    assert_eq!(
        named(&sut, &found),
        [("d-good".into(), 0, 6), ("e-late-nul".into(), 8193, 6),]
    );
    let detail = outcomes(&sut, &view);
    let actual: Vec<_> = detail
        .iter()
        .map(|o| (o.path.as_str(), o.reason, o.error.as_str()))
        .collect();
    assert_eq!(
        actual,
        [
            ("a-binary", BINARY, ""),
            ("b-invalid", NON_UTF8, ""),
            ("c-long", FAILED, "NoSpace"),
        ]
    );
    let p = record(&sut, &view);
    assert_eq!(
        (p.done, p.total, p.matched, p.skipped, p.failed),
        (5, 5, 2, 2, 1)
    );
}

#[test]
fn unopened_directory_is_inert_and_last_root_reader_cancels() {
    let sut = Sut::with_budget("directory-lifecycle", 1);
    sut.source("f", b"needle\n");
    let rd = sut.open_call(args(root(&sut), "needle", 0)).unwrap();
    let matches = ops::lookup(&sut.calls(), rd, "matches").unwrap();
    assert_eq!(sut.read(matches, 0, 24), Err(Error::Busy));
    sut.source("g", b"needle\n");
    let view = sut.held(rd);
    let second = sut.calls().open(rd, Rights::READ).unwrap();
    sut.close(view.h);
    assert_eq!(
        named(&sut, &drained(&sut, matches)),
        [("f".into(), 0, 6), ("g".into(), 0, 6),]
    );
    sut.close(second);
    assert!(ops::info(&sut.calls(), rd).is_err());
    assert!(ops::info(&sut.calls(), matches).is_err());
}

#[test]
fn query_replaces_progress_and_unchanged_polls_do_not_notify() {
    let sut = Sut::with_budget("directory-query", 1);
    sut.source("f", &b"needle\n".repeat(100));
    let view = sut.opened(args(root(&sut), "absent", 0));
    let _watch = sut.watch(view.progress);
    let _matches_watch = sut.watch(view.matches);
    // Scan and lease acquisition, then multiple matcher pauses on one file.
    for _ in 0..4 {
        assert_eq!(sut.read(view.matches, 0, 24), Err(Error::Busy));
    }
    let (_, cursor) = sut.since(0);
    assert_eq!(sut.read(view.matches, 0, 24), Err(Error::Busy));
    assert!(sut.since(cursor).0.is_empty(), "no semantic progress changed");
    let old = sut.info(view.progress);
    sut.seek_call(sought(view.rd, "needle", 0)).unwrap();
    let fresh = ops::lookup(&sut.calls(), view.rd, "progress").unwrap();
    assert_ne!(fresh, view.progress);
    assert!(sut.info(fresh).ctime > old.ctime);
    assert!(ops::info(&sut.calls(), view.progress).is_err());
    let (_, cursor) = sut.since(0);
    let found = drained(&sut, view.matches);
    assert!(found.iter().all(|m| m.len == 6));
    assert!(sut.since(cursor).0.contains(&(view.matches, Kind::Modify)));
    let (_, cursor) = sut.since(0);
    assert_eq!(
        sut.read(view.matches, found.len() as u64 * 24, 24).unwrap(),
        [] as [u8; 0]
    );
    assert!(sut.since(cursor).0.is_empty(), "EOF polls stay quiet");
}

#[test]
fn match_limit_keeps_rows_then_explicitly_refuses_more() {
    let sut = Sut::own_budget("directory-row-limit");
    sut.source("a", &b"x\n".repeat(reovim_search_api::MATCHES));
    sut.source("b", b"x\n");
    let view = sut.opened(args(root(&sut), "x", 0));
    let mut found = Vec::new();
    let mut at = 0;
    let error = loop {
        match sut.read(view.matches, at, 65_520) {
            Ok(bytes) => {
                assert!(!bytes.is_empty(), "overflow must not be EOF");
                at += bytes.len() as u64;
                found.extend(entries(&bytes));
            }
            Err(Error::Busy) => (),
            Err(error) => break error,
        }
    };
    assert_eq!(error, Error::NoSpace);
    assert_eq!(found.len(), reovim_search_api::MATCHES, "named safety bound");
    assert!(found.iter().all(|m| m.len == 1));
    assert_eq!(sut.read(view.matches, at, 24), Err(Error::NoSpace));
    assert_eq!(record(&sut, &view).matched, reovim_search_api::MATCHES as u64);
}

#[derive(Default)]
struct Meter {
    reads: RefCell<Vec<(u64, usize)>>,
    action: RefCell<Option<Box<dyn FnOnce()>>>,
    after: std::cell::Cell<bool>,
    deny: std::cell::Cell<bool>,
}

struct Counted {
    driver: Rc<dyn Driver>,
    meter: Rc<Meter>,
}

impl Driver for Counted {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.driver.lookup(ctx, rd, name)
    }
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.driver.open(ctx, rd, rights)
    }
    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.meter.reads.borrow_mut().push((at, len));
        let action = self.meter.action.borrow_mut().take();
        if self.meter.after.get() {
            let result = self.driver.read(ctx, h, at, len);
            run_action(action);
            return result;
        }
        if let Some(action) = action {
            action();
        }
        self.driver.read(ctx, h, at, len)
    }
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == reovim_sdk::source::hash() && self.meter.deny.replace(false) {
            return Reply::err(Error::Denied);
        }
        self.driver.call(ctx, h, api, method, input)
    }
    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.driver.close(ctx, h)
    }
}

fn measured(test: &str, budget: usize) -> (Sut, Rc<Meter>) {
    let rig = Rig::new(test);
    rig.unload("fs").unwrap();
    let mut fs = reovim_module_fs::boot(rig.dir().to_str().unwrap());
    let meter = Rc::new(Meter::default());
    fs.drivers = fs
        .drivers
        .into_iter()
        .map(|driver| {
            Rc::new(Counted { driver, meter: meter.clone() }) as Rc<dyn Driver>
        })
        .collect();
    rig.load("fs", fs).unwrap();
    let host = Rc::new(Host::over(rig.client(), tick));
    let driver = Rc::new(Search::with_budget(budget));
    host.load("search", driver.clone(), vec![driver]).unwrap();
    let open = cell::resolve(&host.own(), ROOT, "/self/search/open").unwrap();
    (Sut { rig, host, open }, meter)
}

#[test]
fn lease_windows_read_once_even_across_pauses_and_utf8_boundaries() {
    let (sut, meter) = measured("directory-read-once", 101);
    let text = "abé\n".repeat(40_000);
    let source = sut.source("f", text.as_bytes());
    let view = sut.opened(args(root(&sut), "é\\nab", 0));
    assert!(meter.reads.borrow().is_empty(), "unopened work does no I/O");
    let found = drained(&sut, view.matches);
    let expected: Vec<_> = (0..39_999).map(|n| (n * 5 + 2, 5)).collect();
    let got: Vec<_> = found.iter().map(|m| (m.at, m.len)).collect();
    assert_eq!(got, expected);
    assert!(found.iter().all(|m| m.over == source));
    let mut end = 0;
    for &(at, len) in meter.reads.borrow().iter() {
        if len == 0 {
            continue;
        }
        assert_eq!(at, end, "no probing or overlapping lease reads");
        end += len as u64;
    }
    assert_eq!(end, text.len() as u64, "the declared lease extent exactly");
}

#[test]
fn changed_file_is_a_recorded_failure_and_the_next_file_is_searched() {
    let (sut, meter) = measured("directory-stale", 16);
    sut.source("a", &b"needle\n".repeat(20_000));
    sut.source("b", b"needle\n");
    let view = sut.opened(args(root(&sut), "needle", 0));
    let path = sut.rig.dir().join("a");
    *meter.action.borrow_mut() = Some(Box::new(move || {
        std::fs::write(path, "changed").unwrap();
    }));
    assert_eq!(named(&sut, &drained(&sut, view.matches)), [("b".into(), 0, 6)]);
    let detail = outcomes(&sut, &view);
    assert_eq!(
        (detail[0].path.as_str(), detail[0].error.as_str()),
        ("a", "Stale")
    );
    assert_eq!(record(&sut, &view).failed, 1);
}

#[test]
fn close_inside_a_file_read_discards_late_completion() {
    let (sut, meter) = measured("directory-close-in-read", 16);
    sut.source("a", &b"needle\n".repeat(20_000));
    let view = sut.opened(args(root(&sut), "needle", 0));
    let host = sut.host.clone();
    let held = view.h;
    meter.after.set(true);
    *meter.action.borrow_mut() = Some(Box::new(move || {
        ops::close(&host.own(), held).unwrap();
    }));
    for _ in 0..3 {
        let _ = sut.read(view.matches, 0, 24);
    }
    assert!(ops::info(&sut.calls(), view.rd).is_err());
    assert!(ops::bytes(&sut.calls(), view.matches).is_err());
}

#[test]
fn seek_inside_a_file_read_discards_the_old_query_completion() {
    let (sut, meter) = measured("directory-seek-in-read", 16);
    sut.source("a", &b"needle\n".repeat(100));
    let view = sut.opened(args(root(&sut), "absent", 0));
    let host = sut.host.clone();
    let api = sut.open;
    let seek = sought(view.rd, "needle", 0);
    meter.after.set(true);
    *meter.action.borrow_mut() = Some(Box::new(move || {
        let own = host.own();
        let mut ctx = &own as &dyn Calls;
        let h = ctx.open(api, Rights::WRITE).unwrap();
        search::Call(&mut ctx, h).seek(seek).unwrap();
        ops::close(ctx, h).unwrap();
    }));
    let found = drained(&sut, view.matches);
    assert_eq!(
        found.iter().map(|m| (m.at, m.len)).collect::<Vec<_>>(),
        (0..100).map(|n| (n * 7, 6)).collect::<Vec<_>>()
    );
}

fn run_action(action: Option<Box<dyn FnOnce()>>) {
    if let Some(action) = action {
        action();
    }
}

#[test]
fn denied_file_is_reported_and_the_walk_continues() {
    let (sut, meter) = measured("directory-denied", 64);
    let a = sut.source("a", b"needle\n");
    sut.source("b", b"needle\n");
    meter.deny.set(true);
    let view = sut.opened(args(root(&sut), "needle", 0));
    assert_eq!(named(&sut, &drained(&sut, view.matches)), [("b".into(), 0, 6)]);
    let detail = outcomes(&sut, &view);
    assert_eq!(detail[0].over, a);
    assert_eq!(detail[0].reason, FAILED);
    assert_eq!(detail[0].error, "Denied");
    assert_eq!(record(&sut, &view).failed, 1);
}

#[test]
fn buffer_progress_identity_changes_and_buffer_bounds_keep_rows() {
    let sut = Sut::with_budget("buffer-bounded-progress", 1 << 22);
    let source =
        sut.source("f", &b"x\n".repeat(reovim_search_api::MATCHES + 1));
    let view = sut.opened(args(source, "x", 0));
    let old = sut.info(view.progress);
    let bytes = sut
        .read(
            view.matches,
            0,
            u32::try_from(reovim_search_api::MATCHES * 24).unwrap(),
        )
        .unwrap();
    assert!(entries(&bytes).iter().all(|m| m.over == source && m.len == 1));
    assert_eq!(entries(&bytes).len(), reovim_search_api::MATCHES);
    assert_eq!(
        sut.read(view.matches, bytes.len() as u64, 24),
        Err(Error::NoSpace)
    );
    sut.seek_call(sought(view.rd, "absent", 0)).unwrap();
    let fresh = ops::lookup(&sut.calls(), view.rd, "progress").unwrap();
    assert_ne!(fresh, view.progress);
    assert!(sut.info(fresh).ctime > old.ctime);
    assert!(sut.info(fresh).apis.contains(&progress::hash()));
    assert!(ops::info(&sut.calls(), view.progress).is_err());
    assert_eq!(drained(&sut, view.matches), [] as [search::Match; 0]);
}

#[test]
fn a_private_file_row_limit_preserves_the_validated_prefix() {
    let sut = Sut::own_budget("directory-private-limit");
    let source =
        sut.source("f", &b"x\n".repeat(reovim_search_api::MATCHES + 1));
    let view = sut.opened(args(root(&sut), "x", 0));
    let mut at = 0;
    loop {
        match sut.read(view.matches, at, 65_520) {
            Ok(bytes) => {
                assert!(!bytes.is_empty(), "limit must not masquerade as EOF");
                assert!(entries(&bytes).iter().all(|m| m.over == source));
                at += bytes.len() as u64;
            }
            Err(Error::Busy) => (),
            Err(error) => {
                assert_eq!(error, Error::NoSpace);
                break;
            }
        }
    }
    assert_eq!(at, (reovim_search_api::MATCHES * 24) as u64);
}

#[test]
fn cached_directory_windows_preserve_single_source_match_semantics() {
    let sut = Sut::with_budget("directory-shared-fill", 101);
    let text = format!("x{}β\n", "a".repeat(40)).repeat(2000);
    let source = sut.source("f", text.as_bytes());
    for pattern in ["^x.*$", "^", "$", "aβ\\nx", "\\(x\\|β\\)\\+", "\\<a"] {
        let bytes = sut.opened(args(source, pattern, 0));
        let directory = sut.opened(args(root(&sut), pattern, 0));
        assert_eq!(
            drained(&sut, directory.matches),
            drained(&sut, bytes.matches),
            "pattern {pattern}"
        );
        sut.close(bytes.h);
        sut.close(directory.h);
    }
}

#[test]
fn scanning_a_fifo_and_socket_tree_skips_them_without_opening_sources() {
    let (sent, received) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        special_tree();
        sent.send(()).unwrap();
    });
    received
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("special-file traversal blocked");
    worker.join().unwrap();
}

fn special_tree() {
    let (sut, meter) = measured("directory-special-files", 64);
    let fifo = sut.rig.dir().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(fifo)
            .status()
            .unwrap()
            .success()
    );
    let _listener =
        std::os::unix::net::UnixListener::bind(sut.rig.dir().join("socket"))
            .unwrap();
    let source = sut.source("regular", b"needle\n");
    let view = sut.opened(args(root(&sut), "needle", 0));
    let found = drained(&sut, view.matches);
    assert_eq!(found, [search::Match { over: source, at: 0, len: 6 }]);
    assert_eq!(outcomes(&sut, &view), [] as [directory::Outcome; 0]);
    let p = record(&sut, &view);
    assert_eq!((p.done, p.total, p.skipped, p.failed), (1, 1, 0, 0));
    assert_eq!(meter.reads.borrow().as_slice(), [(0, 7), (0, 0)]);
}
