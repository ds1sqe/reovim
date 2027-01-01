//! Directory reply bounds through the real explorer and Vim host.

use super::{Editor, Windows, common, read_current};
use reovim_client::dev;
use reovim_client_api::{directory, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Module, ModuleId, Rd, Reply, Rights,
    Ty,
};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct Mixed {
    watches: Cell<usize>,
    watched_at_enumeration: Cell<bool>,
}

impl Module for Mixed {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let dir = ctx.register(DriverId(0), home, Some("mixed"))?;
        ctx.report(dir, Flags::READ.union(Flags::CONTAINER), &[])?;
        // The parent is blue. Plain cells separate the 4,096 green runs.
        let apis = [window::decl()];
        let alternating = [&apis[..], &[]];
        for i in 0..8192 {
            let name = format!("f{i:04}");
            let rd = ctx.register(DriverId(0), dir, Some(&name))?;
            ctx.report(rd, Flags::READ, alternating[i % 2])?;
        }
        Ok(())
    }
}

impl Driver for Mixed {
    fn lookup(&self, _: &dyn Calls, _: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            self.watched_at_enumeration.set(self.watches.get() > 0);
        }
        Reply::err(Error::Unsupported)
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn watch(&self, _: &dyn Calls, _: Rd, on: bool) -> Reply<()> {
        let held = self.watches.get();
        self.watches.set(if on { held + 1 } else { held - 1 });
        Reply::ok(())
    }
}

fn mixed(it: &Windows) -> (Rc<Mixed>, ModuleId, Rd) {
    let module = Rc::new(Mixed::default());
    let id =
        it.host.load("styles", module.clone(), vec![module.clone()]).unwrap();
    let dir =
        cell::resolve(&it.host.own(), ROOT, "/self/styles/mixed").unwrap();
    (module, id, dir)
}

#[test]
fn edit_refuses_excess_styles_and_keeps_the_file() {
    let (it, mut tui) = Windows::with_tui("directory-refusal");
    let (module, _, dir) = mixed(&it);
    let ctx = it.host.own();
    let home = cell::resolve(&ctx, ROOT, "/self/directories").unwrap();
    let before = ops::children(&ctx, home).unwrap();
    let file = it.view(it.first).over;
    common::completed(&it.host, &mut tui, &format!(":e rd:{}<CR>", dir.0));
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.status.trim_end().ends_with("list directory mixed: Invalid"));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).over, file);
    assert!(frame.lines.iter().any(|line| line.starts_with("alpha")));
    assert_eq!(ops::children(&ctx, home).unwrap(), before);
    assert!(module.watched_at_enumeration.get());
    assert_eq!(module.watches.get(), 0);

    it.rig.file("dir/note", b"a small listing\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.starts_with("note")));
    common::completed(&it.host, &mut tui, "j<CR>");
    assert_eq!(it.editor.text(), "a small listing\n");
}

#[test]
fn refused_startup_listing_leaves_an_editable_empty_window() {
    let it = Windows::starting_at(
        "startup-list-refused",
        false,
        super::Editor::new(),
        None,
    );
    let (_, _, directory) = mixed(&it);
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(service, Some(directory));
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.status.contains("list directory mixed: Invalid"));
    assert_eq!(it.editor.text(), "");
    common::completed(&it.host, &mut tui, "iworking<Esc>");
    assert_eq!(it.editor.text(), "working");
}

#[test]
fn refused_relist_preserves_the_previous_source_and_entry() {
    let it = Windows::new("directory-relist");
    let (module, id, directory) = mixed(&it);
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    let h = ctx.open(service, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut api = directory::Call(&mut calls, h);
    it.rig.file("dir/note", b"");
    let source = api.list(it.source("dir")).unwrap().source;
    let result = api.relist(directory::Relist { source, directory });
    assert_eq!(result.unwrap_err(), Error::Invalid);
    let row = directory::Row { source, row: 1 };
    assert_eq!(api.entry(row).unwrap(), it.source("dir/note"));
    assert_eq!(ops::bytes(&ctx, source).unwrap(), b"../\nnote\n");
    assert_eq!(module.watches.get(), 0);
    // Joining two green runs brings the snapshot exactly to the limit.
    let separator = ops::lookup(&ctx, directory, "f0001").unwrap();
    it.host.calls(id).unregister(separator).unwrap();
    let listed = api.relist(directory::Relist { source, directory }).unwrap();
    assert_eq!(listed.source, source);
    let names =
        window::Span { from: 4, to: 15, style: reovim_client_api::GREEN };
    assert_eq!(listed.spans[1], names);
    assert_eq!(module.watches.get(), 1);
    api.release(source).unwrap();
    assert_eq!(module.watches.get(), 0);
    ops::close(&ctx, h).unwrap();
}

fn outside(name: &str, keys: &str) {
    let (it, mut tui) = Windows::with_tui(name);
    it.rig.file("dir/middle", b"");
    it.rig.file("dir/last", b"");
    common::completed(&it.host, &mut tui, ":e dir<CR>G");
    assert_eq!(it.editor.position().0, 2);
    it.rig.file("dir/first", b"");
    common::completed(&it.host, &mut tui, keys);
    assert_eq!(it.editor.text(), "../\nfirst\nlast\nmiddle\n");
    assert_eq!(it.editor.position().0, 3);
    std::fs::remove_file(it.rig.dir().join("dir/last")).unwrap();
    common::completed(&it.host, &mut tui, keys);
    assert_eq!(it.editor.text(), "../\nfirst\nmiddle\n");
    assert_eq!(it.editor.position().0, 2);
}

#[test]
fn outside_on_key() {
    outside("directory-key", "0");
}

#[test]
fn outside_on_checktime() {
    outside("directory-checktime", ":checktime<CR>");
}

fn reads(it: &Windows, after: impl Fn() + 'static) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let calls = count.clone();
    it.rig.observe(move |op| {
        if let reovim_kernel_interface::Op::Call { api, method: 1, .. } = op
            && *api == reovim_fs_api::members::hash()
        {
            calls.set(calls.get() + 1);
            after();
        }
    });
    count
}

#[test]
fn outside_during_first_read() {
    let (it, mut tui) = Windows::with_tui("directory-during");
    // The mutation lands between the first and last page.
    for i in 0..300 {
        it.rig.file(&format!("dir/old{i}"), b"");
    }
    let new = it.rig.dir().join("dir/new");
    let calls = reads(&it, move || {
        if !new.exists() {
            std::fs::write(&new, b"").unwrap();
        }
    });
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    common::completed(&it.host, &mut tui, "0");
    assert!(it.editor.text().contains("new\n"));
    assert_eq!(calls.get(), 2);
}

#[test]
fn outside_idle_does_not_probe() {
    let (it, mut tui) = Windows::with_tui("directory-idle");
    let calls = probes(&it);
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let start = calls.get();
    // A second of 20 ms terminal ticks, including forced repaints.
    for _ in 0..50 {
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
    }
    assert_eq!(calls.get(), start);
    common::completed(&it.host, &mut tui, "j");
    assert_eq!(calls.get(), start + 1);
}

#[test]
fn outside_large_listing_opens_once_without_overflow() {
    let (it, mut tui) = Windows::with_tui("directory-large");
    for n in 0..2000 {
        it.rig.file(&format!("dir/file{n:04}"), b"");
    }
    let calls = reads(&it, || {});
    common::completed(&it.host, &mut tui, ":e dir<CR>G");
    tui.tick().unwrap();
    let frame = tui.frame(80, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.contains("file1999")));
    let ctx = it.host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let bytes = ops::bytes(&ctx, log).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("overflow caller="));
    assert_eq!(calls.get(), 1);
}

#[test]
fn outside_checktime_without_keyboard_input() {
    use reovim_sdk::dynamic::{self, Value};
    let (it, mut tui) = Windows::with_tui("directory-direct");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    it.rig.file("dir/new", b"");
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/bin/checktime").unwrap();
    let (hash, method) = ops::method(&ctx, rd, "value").unwrap();
    let request = Value::Record(vec![
        ("surface".into(), Value::Utf8("/self/vim".into())),
        ("args".into(), Value::Record(vec![])),
    ]);
    let input = dynamic::encode(&method.input, &request).unwrap();
    ops::call(&ctx, rd, hash, &method, input).unwrap();
    assert_eq!(it.editor.text(), "../\nnew\n");
}

#[test]
fn outside_removed_entry_falls_back_to_its_row() {
    let (it, mut tui) = Windows::with_tui("directory-removed");
    it.rig.file("dir/first", b"");
    it.rig.file("dir/last", b"survived\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>j");
    std::fs::remove_file(it.rig.dir().join("dir/first")).unwrap();
    common::completed(&it.host, &mut tui, "0");
    assert_eq!(it.editor.text(), "../\nlast\n");
    assert_eq!(it.editor.position().0, 1);
    common::completed(&it.host, &mut tui, "<CR>");
    assert_eq!(it.editor.text(), "survived\n");
}

#[test]
fn outside_removed_directory_still_allows_quit() {
    let (it, mut tui) = Windows::with_tui("directory-lost");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    std::fs::remove_dir(it.rig.dir().join("dir")).unwrap();
    let step = common::completed(&it.host, &mut tui, ":qa!<CR>");
    assert_eq!(step, reovim_client_tui::Step::Quit(0));
}

fn failed_listing(name: &str, reason: &str, change: impl FnOnce(&Windows)) {
    let (it, mut tui) = Windows::with_tui(name);
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let dir = it.rig.dir().join("dir");
    let original = std::fs::metadata(&dir).unwrap().permissions();
    change(&it);
    it.rig.file("a", b"reloaded file\n");
    common::completed(&it.host, &mut tui, "j:checktime<CR>");
    let frame = tui.frame(80, 23).unwrap();
    if dir.exists() {
        std::fs::set_permissions(dir, original).unwrap();
    }
    assert!(frame.lines.iter().any(|row| row.contains("reloaded file")));
    assert!(frame.status.contains(reason), "{}", frame.status);
    let ctx = it.host.own();
    let log = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    let history = String::from_utf8(ops::bytes(&ctx, log).unwrap()).unwrap();
    assert_eq!(history.matches(reason).count(), 1, "{history}");
}

#[test]
fn outside_lost_listing_does_not_block_file_reload() {
    failed_listing("directory-gone-file", "dir: directory gone", |it| {
        std::fs::remove_dir(it.rig.dir().join("dir")).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn outside_denied_listing_does_not_block_file_reload() {
    use std::os::unix::fs::PermissionsExt;
    failed_listing("directory-denied-file", "dir: permission denied", |it| {
        it.rig.file("dir/new", b"");
        let mode = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(it.rig.dir().join("dir"), mode).unwrap();
    });
}

#[test]
fn outside_side_checktime_keeps_focus_and_entry() {
    let (it, mut tui) = Windows::with_tui("directory-side-check");
    it.rig.file("dir/middle", b"");
    common::completed(&it.host, &mut tui, ":e dir<CR>G<C-w>l");
    let calls = probes(&it);
    it.rig.file("dir/first", b"");
    it.rig.file("dir/third", b"");
    common::completed(&it.host, &mut tui, "jix<Esc>");
    assert_eq!(calls.get(), 0);
    common::completed(&it.host, &mut tui, ":checktime<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|row| row.starts_with("first")));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.editor.text().contains("xbeta"));
    common::completed(&it.host, &mut tui, "<C-w>h");
    assert_eq!(it.editor.position().0, 2);
}

#[test]
fn outside_side_focus_checks_before_the_next_key() {
    let (it, mut tui) = Windows::with_tui("directory-side-focus");
    common::completed(&it.host, &mut tui, ":e dir<CR><C-w>l");
    it.rig.file("dir/added", b"");
    common::completed(&it.host, &mut tui, "<C-w>h");
    assert_eq!(it.editor.text(), "../\nadded\n");
}

#[test]
fn outside_watched_container_on_tab_return() {
    let (it, mut tui) = Windows::with_tui("directory-watch-tab");
    let text = cell::resolve(&it.host.own(), ROOT, "/module/text").unwrap();
    common::completed(&it.host, &mut tui, &format!(":e rd:{}<CR>", text.0));
    let before = it.editor.text();
    assert!(before.contains("open\n"));
    common::completed(&it.host, &mut tui, ":tabnew b<CR>gt");
    let after = it.editor.text();
    assert!(after.contains("open\n") && after != before, "{after}");
}

#[test]
fn outside_visual_yank_follows_both_entries() {
    let (it, mut tui) = Windows::with_tui("directory-visual");
    for name in ["f1", "f2", "f3", "f4"] {
        it.rig.file(&format!("dir/{name}"), b"");
    }
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    common::completed(&it.host, &mut tui, "4GVj");
    assert_eq!(it.editor.position().0, 4);
    it.rig.file("dir/a0", b"");
    it.rig.file("dir/a1", b"");
    common::completed(&it.host, &mut tui, "y");
    tui.tick().unwrap();
    assert_eq!(common::cat(&it.host, "registers/0"), "f3\nf4\n");
}

#[test]
fn outside_cancel_search_restores_visual_entries() {
    let (it, mut tui) = Windows::with_tui("directory-search");
    let search = Rc::new(reovim_module_search::Search::new());
    it.host.load("search", search.clone(), vec![search]).unwrap();
    for i in 1..=9 {
        it.rig.file(&format!("dir/f{i}"), b"");
    }
    common::completed(&it.host, &mut tui, ":e dir<CR>4GVj/f8");
    assert_eq!(it.editor.position().0, 8);
    it.rig.file("dir/a0", b"");
    it.rig.file("dir/a1", b"");
    common::completed(&it.host, &mut tui, "<Esc>y");
    tui.tick().unwrap();
    assert_eq!(common::cat(&it.host, "registers/0"), "f3\nf4\n");
}

#[test]
fn outside_backward_visual_keeps_columns() {
    let (it, mut tui) = Windows::with_tui("directory-backward");
    it.rig.file("dir/first", b"");
    it.rig.file("dir/second", b"");
    common::completed(&it.host, &mut tui, ":e dir<CR>Gllvk");
    it.rig.file("dir/added", b"");
    common::completed(&it.host, &mut tui, "y");
    tui.tick().unwrap();
    assert_eq!(common::cat(&it.host, "registers/0"), "rst\nsec");
}

fn probes(it: &Windows) -> Rc<Cell<usize>> {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    it.rig.observe(move |op| {
        if let reovim_kernel_interface::Op::Call { api, method: 0, .. } = op
            && *api == reovim_fs_api::members::hash()
        {
            count.set(count.get() + 1);
        }
    });
    calls
}

#[test]
fn write_all_from_a_listing_saves_files_and_skips_the_listing() {
    let (it, mut tui) = Windows::with_tui("listing-write-all");
    it.rig.file("dir/note", b"note\n");
    common::completed(&it.host, &mut tui, ":e dir/note<CR>iX<Esc>:e .<CR>");
    let listing = it.api(read_current).unwrap().window;
    assert_eq!(it.api(|c| c.inspect(listing)).unwrap().place, "side");
    common::completed(&it.host, &mut tui, ":wa<CR>");
    assert_eq!(it.editor.message(), "written");
    assert_eq!(it.rig.disk("dir/note"), b"Xnote\n");
    assert_eq!(it.api(read_current).unwrap().window, listing);
    common::completed(&it.host, &mut tui, ":q<CR>iY<Esc>:e .<CR>");
    std::fs::remove_dir_all(it.rig.dir().join("dir")).unwrap();
    common::completed(&it.host, &mut tui, ":wa<CR>");
    assert_eq!(it.editor.message(), "written; made directory dir/");
    assert_eq!(it.rig.disk("dir/note"), b"YXnote\n");
}

#[cfg(unix)]
#[test]
fn chmod_alone_reports_a_refused_listing_and_restoring_access_reloads() {
    use std::os::unix::fs::PermissionsExt;
    let (it, mut tui) = Windows::with_tui("directory-mode");
    it.rig.file("dir/item", b"");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let dir = it.rig.dir().join("dir");
    let original = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .unwrap();
    common::completed(&it.host, &mut tui, "j");
    let after_key = tui.frame(80, 23).unwrap();
    common::completed(&it.host, &mut tui, ":checktime<CR>");
    let checked = tui.frame(80, 23).unwrap();
    std::fs::set_permissions(&dir, original).unwrap();
    assert!(
        checked.status.contains("dir: permission denied"),
        "{}",
        checked.status
    );
    assert!(after_key.status.contains("list directory: Denied"));
    assert_eq!(it.editor.position().0, 1);
    it.rig.file("dir/new", b"");
    common::completed(&it.host, &mut tui, "0");
    assert_eq!(it.editor.text(), "../\nitem\nnew\n");
}

#[test]
fn a_refresh_error_survives_the_key_that_found_it() {
    let (it, mut tui) = Windows::with_tui("directory-read-error");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let dir = it.rig.dir().join("dir");
    std::fs::remove_dir(&dir).unwrap();
    common::completed(&it.host, &mut tui, "0");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.status.contains("list directory: Gone"), "{}", frame.status);
    std::fs::create_dir(dir).unwrap();
    it.rig.file("dir/restored", b"");
    common::completed(&it.host, &mut tui, "j");
    // Reloading the rows can defer motion until folds settle.
    tui.tick().unwrap();
    assert_eq!(it.editor.position().0, 1);
    assert!(!tui.frame(80, 23).unwrap().status.contains("Gone"));
}

#[cfg(unix)]
fn retry_listing(
    case: &str,
    before: &str,
    refused: &str,
    retry: &str,
    reason: &str,
) {
    use std::os::unix::fs::PermissionsExt;
    let (it, mut tui) = Windows::with_tui(case);
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    it.rig.file("dir/item", b"");
    common::completed(&it.host, &mut tui, before);
    let dir = it.rig.dir().join("dir");
    let original = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .unwrap();
    common::completed(&it.host, &mut tui, refused);
    let failed = tui.frame(80, 23).unwrap().status;
    std::fs::set_permissions(&dir, original).unwrap();
    assert!(failed.contains(reason), "{failed}");
    it.rig.file("dir/new", b"");
    common::completed(&it.host, &mut tui, retry);
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert_eq!(it.editor.text(), "../\nitem\nnew\n");
    assert!(!frame.status.contains(reason), "{}", frame.status);
    let ctx = it.host.own();
    let log = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    let history = String::from_utf8(ops::bytes(&ctx, log).unwrap()).unwrap();
    assert!(history.contains(reason), "{history}");
}

#[cfg(unix)]
#[test]
fn retry_listing_open() {
    retry_listing("retry-open", "j", ":e dir<CR>", ":e dir<CR>", "Denied");
}

#[cfg(unix)]
#[test]
fn retry_listing_refresh() {
    retry_listing("retry-refresh", ":e dir<CR>", "jk", "j", "Denied");
}

#[test]
fn retry_listing_gone() {
    let (it, mut tui) = Windows::with_tui("retry-gone");
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let dir = it.rig.dir().join("dir");
    std::fs::remove_dir(&dir).unwrap();
    common::completed(&it.host, &mut tui, "j");
    let failed = tui.frame(80, 23).unwrap().status;
    assert!(failed.contains("Gone"), "{failed}");
    std::fs::create_dir(dir).unwrap();
    it.rig.file("dir/restored", b"");
    common::completed(&it.host, &mut tui, "j");
    tui.tick().unwrap();
    assert_eq!(it.editor.text(), "../\nrestored\n");
    let row = tui.frame(80, 23).unwrap().status;
    assert!(!row.contains("Gone"), "{row}");
}

/// `a` holds unsaved text, `b` is shown, and another program has made
/// `a` a directory.
fn unsaved_over_a_directory(name: &str) -> (Windows, reovim_client_tui::Tui) {
    let (it, mut tui) = Windows::with_tui(name);
    common::completed(&it.host, &mut tui, "iX<Esc>:e b<CR>");
    assert_eq!(it.editor.text(), "other\n");
    let a = it.rig.dir().join("a");
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(a).unwrap();
    it.rig.file("a/y", b"why\n");
    (it, tui)
}

const UNSAVED: &str = "Xalpha\nbeta\ngamma\ndelta\n";

#[test]
fn an_open_buffer_is_reached_while_a_directory_is_in_its_place() {
    let ways = [
        ":qa<CR>",
        ":e a<CR>",
        ":b 0<CR>",
        ":bn<CR>",
        ":bp<CR>",
        "<C-^>",
        ":split a<CR>",
        ":wa<CR>:qa<CR>",
        ":explore<CR>j<CR>",
    ];
    for (at, way) in ways.into_iter().enumerate() {
        let name = format!("kind-open-{at}");
        let (it, mut tui) = unsaved_over_a_directory(&name);
        // A refused `:wa` drops what is typed before its answer.
        for line in way.split_inclusive("<CR>") {
            common::completed(&it.host, &mut tui, line);
        }
        let row = tui.frame(80, 23).unwrap().status;
        assert_eq!(it.editor.text(), UNSAVED, "{way}: {row}");
        common::completed(&it.host, &mut tui, ":w copy<CR>");
        assert_eq!(it.rig.disk("copy"), UNSAVED.as_bytes(), "{way}");
    }
}

#[test]
fn an_open_buffer_is_reached_when_its_file_is_back() {
    let (it, mut tui) = unsaved_over_a_directory("kind-back");
    common::completed(&it.host, &mut tui, ":e a<CR>:e b<CR>");
    std::fs::remove_dir_all(it.rig.dir().join("a")).unwrap();
    it.rig.file("a", b"new\n");
    common::completed(&it.host, &mut tui, ":e a<CR>");
    assert_eq!(it.editor.text(), UNSAVED);
}

#[test]
fn a_listed_directory_that_is_a_file_now_opens_as_one() {
    let (it, mut tui) = Windows::with_tui("kind-listed");
    common::completed(&it.host, &mut tui, ":e dir<CR>:e b<CR>");
    std::fs::remove_dir(it.rig.dir().join("dir")).unwrap();
    it.rig.file("dir", b"a file\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    assert_eq!(it.editor.text(), "a file\n");
}

/// A Client of its own on the Server of `rig`, with `b` shown.
fn client(
    rig: &reovim_rig::Rig,
) -> (Rc<reovim_client::Host>, Rc<Editor>, reovim_client_tui::Tui) {
    let host = rig.utilities();
    let provider = reovim_plugin_explorer::provider();
    host.load("directories", provider.module, provider.drivers).unwrap();
    let service =
        cell::resolve(&host.own(), ROOT, "/self/directories/list").unwrap();
    let editor = Editor::new();
    editor.directory_provider(service, None);
    let vim = editor.clone();
    let table: dev::Table = Box::new(move |want| match want {
        dev::Want::Container => {
            Some(("explorer".into(), reovim_plugin_explorer::boot()))
        }
        _ => Some(("vim".into(), vim.booted())),
    });
    let root =
        dev::boot(&host, table, dev::Clip::none(), "", Some("b"), None, "")
            .unwrap();
    let mini = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", mini.module, mini.drivers).unwrap();
    let mut tui = reovim_client_tui::Tui::open(host.clone(), root).unwrap();
    tui.frame(80, 23).unwrap();
    (host, editor, tui)
}

/// Another Client has no draft of it, but the server holds the Buffer.
#[test]
fn another_client_reaches_the_buffer_over_a_directory() {
    let (it, _tui) = unsaved_over_a_directory("kind-peer");
    let (host, editor, mut tui) = client(&it.rig);
    common::completed(&host, &mut tui, ":e a<CR>");
    let row = tui.frame(80, 23).unwrap().status;
    assert_eq!(editor.text(), UNSAVED, "{row}");
}

/// The text module of a Server that lacks the call for unsaved text.
struct Older(reovim_module_text::Text);

impl Module for Older {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.0.start(ctx, home)
    }
}

impl Driver for Older {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        Driver::open(&self.0, ctx, rd, rights)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        Driver::read(&self.0, ctx, h, at, len)
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        Driver::write(&self.0, ctx, h, at, buf)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == reovim_module_text::unsaved::hash() {
            return Reply::err(Error::Unsupported);
        }
        Driver::call(&self.0, ctx, h, api, method, input)
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        Driver::close(&self.0, ctx, h)
    }
}

fn older(rig: &reovim_rig::Rig) {
    rig.unload("text").unwrap();
    let text = Rc::new(Older(reovim_module_text::Text::new()));
    let drivers: Vec<Rc<dyn Driver>> = vec![text.clone()];
    let booted = reovim_kernel_interface::Booted { module: text, drivers };
    rig.load("text", booted).unwrap();
}

#[test]
fn an_older_server_still_has_its_directories_listed() {
    let rig = reovim_rig::Rig::new("kind-older");
    rig.file("b", b"other\n");
    std::fs::create_dir(rig.dir().join("dir")).unwrap();
    rig.file("dir/y", b"why\n");
    older(&rig);
    for way in [":e dir<CR>", ":explore dir<CR>"] {
        let (host, editor, mut tui) = client(&rig);
        common::completed(&host, &mut tui, way);
        let row = tui.frame(80, 23).unwrap().status;
        assert_eq!(editor.text(), "../\ny\n", "{way}: {row}");
    }
}

/// The ways to `a` where only this Client knows that its text is unsaved.
const OWN: [&str; 5] = [
    ":qa<CR>",
    ":e a<CR>",
    ":explore a<CR>",
    ":explore<CR>j<CR>",
    ":split a<CR>",
];

/// `way` leads from `b` to the unsaved text over a directory, which a write
/// under another name saves.
fn reaches(
    rig: &reovim_rig::Rig,
    (host, editor, tui): &mut (
        Rc<reovim_client::Host>,
        Rc<Editor>,
        reovim_client_tui::Tui,
    ),
    way: &str,
) {
    assert_eq!(editor.text(), "other\n");
    let a = rig.dir().join("a");
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(a).unwrap();
    rig.file("a/y", b"why\n");
    let source = cell::resolve(&host.own(), ROOT, "/module/fs/root/a").unwrap();
    assert!(reovim_text_api::lists(&host.own(), source).unwrap());
    common::completed(host, tui, way);
    let row = tui.frame(80, 23).unwrap().status;
    assert_eq!(editor.text(), "Xalpha\n", "{way}: {row}");
    common::completed(host, tui, ":w copy<CR>");
    assert_eq!(rig.disk("copy"), b"Xalpha\n", "{way}");
}

#[test]
fn text_only_this_client_holds_unsaved_is_reached() {
    for (at, way) in OWN.into_iter().enumerate() {
        let rig = reovim_rig::Rig::new(&format!("kind-own-{at}"));
        rig.file("a", b"alpha\n");
        rig.file("b", b"other\n");
        let mut this = client(&rig);
        let (peer, _, mut view) = client(&rig);
        common::completed(&this.0, &mut this.2, ":e a<CR>");
        common::completed(&peer, &mut view, ":e a<CR>iY<Esc>");
        common::completed(&this.0, &mut this.2, "iX<Esc>");
        common::completed(&peer, &mut view, "u");
        common::completed(&this.0, &mut this.2, ":e b<CR>");
        reaches(&rig, &mut this, way);
    }
}

#[test]
fn unsaved_text_is_reached_on_an_older_server() {
    for (at, way) in OWN.into_iter().enumerate() {
        let rig = reovim_rig::Rig::new(&format!("kind-older-own-{at}"));
        rig.file("a", b"alpha\n");
        rig.file("b", b"other\n");
        older(&rig);
        let mut this = client(&rig);
        let keys = ":e a<CR>iX<Esc>:e b<CR>";
        common::completed(&this.0, &mut this.2, keys);
        reaches(&rig, &mut this, way);
    }
}

/// `a` is open and saved, `b` is shown, and `a` is a directory now, as a
/// change of branch makes it.
fn saved_over_a_directory(name: &str) -> (Windows, reovim_client_tui::Tui) {
    let (it, mut tui) = Windows::with_tui(name);
    common::completed(&it.host, &mut tui, ":e b<CR>");
    let a = it.rig.dir().join("a");
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(a).unwrap();
    it.rig.file("a/y", b"why\n");
    (it, tui)
}

/// A name goes to the directory; what names the Buffer goes to the Buffer.
#[test]
fn an_open_saved_buffer_leaves_its_name_to_the_directory() {
    let listing = "../\ny\n";
    let text = "alpha\nbeta\ngamma\ndelta\n";
    let ways = [
        (":e a<CR>", listing),
        (":explore a<CR>", listing),
        (":explore<CR>j<CR>", listing),
        (":split a<CR>", "other\n"),
        (":b 0<CR>", text),
        (":bn<CR>", text),
        (":bp<CR>", text),
        ("<C-^>", text),
        (":split #<CR>", text),
        (":b 0<CR>:split<CR>", text),
    ];
    for (at, (way, shown)) in ways.into_iter().enumerate() {
        let (it, mut tui) = saved_over_a_directory(&format!("kind-saved-{at}"));
        common::completed(&it.host, &mut tui, way);
        let row = tui.frame(80, 23).unwrap().status;
        assert_eq!(it.editor.text(), shown, "{way}: {row}");
    }
}

/// `b` becomes a directory while it is listed as a file.
#[test]
fn a_listed_file_that_is_a_directory_now_is_listed() {
    let (it, mut tui) = Windows::with_tui("kind-entered");
    common::completed(&it.host, &mut tui, ":explore<CR>");
    let b = it.rig.dir().join("b");
    std::fs::remove_file(&b).unwrap();
    std::fs::create_dir(b).unwrap();
    it.rig.file("b/y", b"why\n");
    common::completed(&it.host, &mut tui, "j<CR>");
    let row = tui.frame(80, 23).unwrap().status;
    assert_eq!(it.editor.text(), "../\ny\n", "{row}");
}

#[test]
fn checktime_and_edit_say_that_a_directory_is_in_the_place() {
    let (it, mut tui) = unsaved_over_a_directory("kind-said");
    common::completed(&it.host, &mut tui, ":checktime<CR>");
    assert_eq!(it.editor.message(), "\"a\" is a directory now");
    common::completed(&it.host, &mut tui, ":e a<CR>:e!<CR>");
    assert_eq!(it.editor.message(), "E502: \"a\" is a directory");
    assert_eq!(it.editor.text(), UNSAVED);
}

/// What is closed and saved goes by the disk: the listing.
#[test]
fn a_closed_buffer_does_not_hide_the_directory() {
    let (it, mut tui) = Windows::with_tui("kind-closed");
    common::completed(&it.host, &mut tui, ":e b<CR>:bd a<CR>");
    let a = it.rig.dir().join("a");
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(a).unwrap();
    it.rig.file("a/y", b"why\n");
    common::completed(&it.host, &mut tui, ":e a<CR>");
    assert_eq!(it.editor.text(), "../\ny\n");
}

#[cfg(unix)]
#[test]
fn retry_listing_checktime() {
    retry_listing(
        "retry-check",
        ":e dir<CR>",
        ":checktime<CR>",
        "j",
        "permission denied",
    );
}

#[cfg(unix)]
#[test]
fn another_directory_does_not_answer_the_failed_open() {
    use std::os::unix::fs::PermissionsExt;
    let (it, mut tui) = Windows::with_tui("other-dir");
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    std::fs::create_dir(it.rig.dir().join("empty")).unwrap();
    let dir = it.rig.dir().join("dir");
    let original = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    std::fs::set_permissions(&dir, original).unwrap();
    common::completed(&it.host, &mut tui, ":e empty<CR>");
    assert_eq!(it.editor.text(), "../\n");
    let row = tui.frame(80, 23).unwrap().status;
    assert!(row.contains("list directory dir: Denied"), "{row}");
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let row = tui.frame(80, 23).unwrap().status;
    assert!(!row.contains("Denied"), "{row}");
}

#[cfg(unix)]
#[test]
fn startup_retry_clears_the_single_opening_error_after_init() {
    use std::os::unix::fs::PermissionsExt;
    let editor = super::Editor::with_init("set ic".into());
    editor.hold_init(true);
    let it = Windows::starting_at("startup-retry", false, editor, None);
    it.editor.hold_init(false);
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    it.rig.file("dir/item", b"");
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(service, Some(it.source("dir")));
    let dir = it.rig.dir().join("dir");
    let original = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .unwrap();
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    // The turn after the first frame has the notice.
    tui.frame(80, 23).unwrap();
    tui.tick().unwrap();
    let failed = tui.frame(80, 23).unwrap().status;
    std::fs::set_permissions(&dir, original).unwrap();
    let error = "list directory dir: Denied";
    assert!(failed.contains(error), "{failed}");
    let log = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    let history = String::from_utf8(ops::bytes(&ctx, log).unwrap()).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let row = tui.frame(80, 23).unwrap().status;
    assert_eq!(it.editor.text(), "../\nitem\n");
    assert_eq!(history.matches(error).count(), 1, "{history}");
    assert!(history.contains("vim [err] list directory dir: Denied"));
    assert!(!row.contains("Denied"), "{row}");
    assert_eq!(ops::bytes(&ctx, log).unwrap(), history.as_bytes());
}

/// The cell `path` in words, by the type it declares for its value.
fn printed(ctx: &dyn Calls, path: &str) -> String {
    let rd = cell::resolve(ctx, ROOT, path).unwrap();
    let apis = ops::info(ctx, rd).unwrap().apis;
    let [hash] = apis[..] else { panic!("{path} declares {apis:?}") };
    let decl = ops::decl(ctx, hash).unwrap();
    assert!(decl.methods.is_empty(), "{path} is a value, no service");
    let (name, fields) = decl.records[0].clone();
    let bytes = ops::bytes(ctx, rd).unwrap();
    let ty = Ty::Record(name, fields);
    String::from_utf8(reovim_sdk::dynamic::show(&ty, &bytes).unwrap()).unwrap()
}

#[test]
fn a_shell_reads_the_windows_and_the_listing_by_name() {
    let (it, mut tui) = Windows::with_tui("shell-cells");
    it.rig.file("dir/note", b"");
    std::fs::create_dir(it.rig.dir().join("other")).unwrap();
    common::completed(&it.host, &mut tui, ":vsplit<CR>:e dir<CR>");
    tui.frame(80, 23).unwrap();
    let ctx = it.host.own();
    let names = |path: &str| -> Vec<String> {
        let at = cell::resolve(&ctx, ROOT, path).unwrap();
        ops::children(&ctx, at)
            .unwrap()
            .into_iter()
            .map(|rd| ops::info(&ctx, rd).unwrap().name.unwrap_or_default())
            .collect()
    };
    let windows = names("/self/dev/windows");
    assert_eq!(names("/self/vim/windows"), windows);
    for window in &windows {
        let at = format!("/self/dev/windows/{window}");
        let size = printed(&ctx, &format!("{at}/size"));
        assert!(size.contains("cols") && size.contains("rows"), "{size}");
        for cell in ["view", "current"] {
            let view = printed(&ctx, &format!("{at}/{cell}"));
            assert!(view.contains("cursor"), "{view}");
        }
    }
    assert_eq!(names("/self/directories"), ["list", "0"]);
    let text =
        |path: &str| ops::bytes(&ctx, cell::resolve(&ctx, ROOT, path).unwrap());
    assert_eq!(text("/self/directories/0").unwrap(), b"../\nnote\n");
    assert_eq!(text("/self/directories/list"), Err(Error::Unsupported));
    assert_eq!(text("/self/vim/point").unwrap(), b"/self/directories/0:1\n");
    common::completed(&it.host, &mut tui, ":q<CR>:e other<CR>");
    let row = tui.frame(80, 23).unwrap().status;
    assert!(row.starts_with("other "), "{row}");
    let listings = names("/self/directories");
    assert_eq!(listings.last().unwrap(), "1", "{listings:?}");
}

#[test]
fn a_window_keeps_its_name_when_it_shows_another_file() {
    let (it, mut tui) = Windows::with_tui("shell-window-name");
    let ctx = it.host.own();
    let mode = "/self/vim/windows/0/mode";
    let before = cell::resolve(&ctx, ROOT, mode).unwrap();
    common::completed(&it.host, &mut tui, ":e b<CR>");
    let after = cell::resolve(&ctx, ROOT, mode).unwrap();
    assert_ne!(before, after, "the file has a context of its own");
    assert_eq!(ops::bytes(&ctx, after).unwrap(), b"normal\n");
}
