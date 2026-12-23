//! Resolve the declared service through the same tree as a cli caller.

use reovim_client::dev::{self, Clip};
use reovim_client_api::{buffers, diagnostics, draft, exec, notebook};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_rig::{Rig, bins};
use reovim_sdk::{cell, ops, walk::ROOT};

fn load(host: &std::rc::Rc<reovim_client::Host>) {
    dev::boot(host, Box::new(|_| None), Clip::none(), "", None, None, "")
        .unwrap();
    let booted = reovim_plugin_notebook::boot();
    host.load("notebook", booted.module, booted.drivers).unwrap();
}

fn open(
    ctx: &dyn Calls,
    path: &str,
) -> (reovim_kernel_interface::Rd, reovim_kernel_interface::Handle) {
    let rd = cell::resolve(ctx, ROOT, path).unwrap();
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
    (rd, h)
}

fn runtime_snapshot(mut ctx: &dyn Calls) -> diagnostics::Snapshot {
    let rd = cell::resolve(ctx, ROOT, "/self/notebook/0/diagnostics").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let snapshot = diagnostics::Call(&mut ctx, h).snapshot().unwrap();
    ops::close(ctx, h).unwrap();
    snapshot
}

fn generation(mut ctx: &dyn Calls, rd: Rd) -> u64 {
    let h = ctx.open(rd, Rights::READ).unwrap();
    let version = draft::Call(&mut ctx, h).generation().unwrap();
    ops::close(ctx, h).unwrap();
    version
}

fn decode<T: reovim_sdk::Decode>(
    ctx: &dyn Calls,
    rd: reovim_kernel_interface::Rd,
) -> T {
    reovim_sdk::decode(&ops::bytes(ctx, rd).unwrap()).unwrap()
}

fn listed(ctx: &dyn Calls, path: &str) {
    let listing =
        bins::line(ctx, "/self/term", &format!("stat {path}")).unwrap();
    let shown = String::from_utf8(listing.output).unwrap();
    for method in ["run", "run_at", "cells", "result", "restart"] {
        assert!(shown.contains(method), "{shown}");
    }
}

#[test]
fn cells_share_a_real_draft_session_and_keep_latest_located_results() {
    let rig = Rig::new("notebook-cells");
    let source = b"# %%\n// preamble\n# %%\nx = 2\n# %%\nx * 3\n";
    rig.file("demo.fipe", source);
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let path = format!("/self/notebook/{name}");
    let (rd, h) = open(ctx, &path);
    assert!(ops::info(ctx, rd).unwrap().apis.contains(&notebook::hash()));
    assert_eq!(notebook::Call(&mut ctx, h).result(1), Err(Error::Invalid));
    assert_eq!(notebook::Call(&mut ctx, h).run(3), Err(Error::Invalid));
    assert_eq!(notebook::Call(&mut ctx, h).run_at(999), Err(Error::Invalid));
    let first: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!((first.cell, first.from, first.to), (1, 22, 28));
    assert_eq!(first.generation, generation(ctx, draft));
    assert_eq!(first.result.tier, 0, "{first:?}");
    let second: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run_at(28).unwrap());
    assert_eq!((second.cell, second.from, second.to), (2, 33, 39));
    assert_eq!(second.result.output, b"6\n");
    assert_eq!(second.result.values[0].line, 1);
    assert_eq!(second.result.values[0].output, b"6\n");
    let prefix = &source[..usize::try_from(second.from).unwrap()];
    let before = core::str::from_utf8(prefix).unwrap().lines().count();
    assert_eq!(before as u64 + second.result.values[0].line, 6);
    let held: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).result(2).unwrap());
    assert_eq!(held, second);
    let summaries: notebook::Cells =
        decode(ctx, notebook::Call(&mut ctx, h).cells().unwrap());
    assert_eq!(
        summaries
            .runs
            .iter()
            .map(|run| (run.cell, run.tier))
            .collect::<Vec<_>>(),
        [(1, 0), (2, 0)]
    );
    let (_, draft_h) = open(ctx, &format!("/self/dev/buffers/{name}"));
    reovim_text_api::text::Call(&mut ctx, draft_h)
        .replace(reovim_text_api::text::Edit {
            at: 26,
            len: 1,
            text: "4".into(),
        })
        .unwrap();
    let rerun: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_ne!(rerun.generation, first.generation);
    let held: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).result(1).unwrap());
    assert_eq!(held, rerun);
    let later: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run_at(39).unwrap());
    assert_eq!(later.result.output, b"12\n");
    reovim_text_api::text::Call(&mut ctx, draft_h)
        .replace(reovim_text_api::text::Edit {
            at: 22,
            len: 6,
            text: "x = 9\n1 / 0\n".into(),
        })
        .unwrap();
    let failed: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(failed.result.tier, 2);
    let later: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(2).unwrap());
    assert_eq!(later.result.output, b"12\n");
    notebook::Call(&mut ctx, h).restart().unwrap();
    let summaries: notebook::Cells =
        decode(ctx, notebook::Call(&mut ctx, h).cells().unwrap());
    assert_eq!(summaries.runs, []);
    assert_eq!(notebook::Call(&mut ctx, h).result(1), Err(Error::Invalid));
    let unknown: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(2).unwrap());
    assert_eq!(unknown.result.tier, 2);
    assert!(
        unknown
            .result
            .diagnostics
            .contains(&format!("/self/dev/buffers/{name}:cell 2")),
        "{unknown:?}"
    );
    listed(ctx, &path);
    let reply = notebook::Call(&mut ctx, h).cells().unwrap();
    buffers::Call(&mut ctx, list).close(draft).unwrap();
    assert!(notebook::Call(&mut ctx, h).cells().is_err());
    assert!(ops::info(ctx, rd).is_err());
    assert!(ops::info(ctx, reply).is_err());
    for handle in [h, draft_h, list] {
        ops::close(ctx, handle).unwrap();
    }
    assert_eq!(rig.disk("demo.fipe"), source);
}

#[test]
fn exec_version_five_resolves_and_runs_restart() {
    let rig = Rig::new("notebook-restart-contract");
    let host = rig.scripted();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let (hash, method) = ops::method(ctx, rd, "restart").unwrap();
    assert_eq!(hash, exec::hash());
    assert_eq!(method.name, "restart");
    let declaration = ops::decl(ctx, hash).unwrap();
    assert_eq!(declaration.ver, 5);
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    assert_eq!(exec::Call(&mut ctx, h).restart("/self/term".into()), Ok(()));
    ops::close(ctx, h).unwrap();
    let result = bins::line(
        ctx,
        "/self/term",
        concat!(
            "use client.exec\n",
            "exec.restart (exec.at /self/fipe/exec) \"/self/term\""
        ),
    )
    .unwrap();
    assert!(result.diagnostics.is_empty(), "{result:?}");
    assert!(result.fault.contains("Busy"), "{result:?}");
}

#[test]
fn whole_empty_and_marker_only_drafts_run_and_busy_keeps_records() {
    let rig = Rig::new("notebook-empty-busy");
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let draft = buffers::Call(&mut ctx, list).scratch().unwrap();
    let surface = ops::where_is(ctx, draft).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let path = format!("/self/notebook/{name}");
    let (node, h) = open(ctx, &path);
    let (_, dh) = open(ctx, &surface);
    let mut previous = 0;
    for (text, from, to, output) in [
        ("", 0, 0, ""),
        ("# %%", 4, 4, ""),
        ("# %%\n", 5, 5, ""),
        ("42", 0, 2, "42\n"),
    ] {
        reovim_text_api::text::Call(&mut ctx, dh)
            .replace(reovim_text_api::text::Edit {
                at: 0,
                len: previous,
                text: text.into(),
            })
            .unwrap();
        previous = text.len() as u64;
        let run: notebook::Run =
            decode(ctx, notebook::Call(&mut ctx, h).run_at(previous).unwrap());
        assert_eq!((run.cell, run.from, run.to), (0, from, to));
        assert_eq!(run.result.tier, 0, "{run:?}");
        assert_eq!(run.result.output, output.as_bytes());
    }
    let held: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).result(0).unwrap());
    let retained = notebook::Call(&mut ctx, h).result(0).unwrap();
    let retained = ctx.open(retained, Rights::READ).unwrap();
    for call in [
        format!("notebook.run (notebook.at {path}) 0"),
        format!("notebook.restart (notebook.at {path})"),
    ] {
        let result =
            bins::line(ctx, &surface, &format!("use client.notebook\n{call}"))
                .unwrap();
        assert!(result.fault.contains("Busy"), "{result:?}");
        let latest: notebook::Run =
            decode(ctx, notebook::Call(&mut ctx, h).result(0).unwrap());
        assert_eq!(latest, held);
    }
    let retained_bytes = ops::read(ctx, retained, 0, 4096).unwrap();
    assert_eq!(reovim_sdk::decode::<notebook::Run>(&retained_bytes), Ok(held));
    ops::close(ctx, retained).unwrap();
    buffers::Call(&mut ctx, list).close(draft).unwrap();
    let home = cell::resolve(ctx, ROOT, "/self/notebook").unwrap();
    assert!(ops::lookup(ctx, home, "missing").is_err());
    assert!(ops::info(ctx, node).is_err());
    assert!(ops::lookup(ctx, home, &name).is_err());
    ops::close(ctx, h).unwrap();
    ops::close(ctx, dh).unwrap();
    ops::close(ctx, list).unwrap();
}

#[test]
fn an_unrun_draft_needs_no_notebook_source_representation() {
    let rig = Rig::new("notebook-unrun-bytes");
    rig.file("bytes", b"\xff\n");
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/bytes").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let node =
        cell::resolve(ctx, ROOT, &format!("/self/notebook/{name}/looks"))
            .unwrap();
    let h = ctx.open(node, Rights::READ).unwrap();
    let range = reovim_client_api::looks::Range {
        window: reovim_client_api::NONE,
        from: 0,
        to: 2,
    };
    assert_eq!(
        reovim_client_api::looks::Call(&mut ctx, h)
            .lines(range.clone())
            .unwrap(),
        []
    );
    assert_eq!(
        reovim_client_api::looks::Call(&mut ctx, h).runs(range).unwrap().items,
        []
    );
    ops::shut(ctx, &[list, h]);
}

#[test]
fn next_and_all_use_source_cells_and_stop_after_a_failed_result() {
    let rig = Rig::new("notebook-next-all");
    rig.file("demo.fipe", b"x = 2\n# %%\nx * 3\n# %%\nmissing\n# %%\nx * 9\n");
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let (_, h) = open(ctx, &format!("/self/notebook/{name}"));
    let next: notebook::Next =
        decode(ctx, notebook::Call(&mut ctx, h).run_next(0).unwrap());
    assert_eq!(next.run.cell, 0);
    assert_eq!(next.run.result.tier, 0);
    assert_eq!(next.at, 11);
    let marker: notebook::Next =
        decode(ctx, notebook::Call(&mut ctx, h).run_next(6).unwrap());
    assert_eq!(marker.run.cell, 1);
    assert_eq!(marker.run.result.output, b"6\n");
    assert_eq!(marker.at, 22);
    let final_cell: notebook::Next =
        decode(ctx, notebook::Call(&mut ctx, h).run_next(38).unwrap());
    assert_eq!(final_cell.run.cell, 3);
    assert_eq!(final_cell.at, 38);
    notebook::Call(&mut ctx, h).restart().unwrap();
    let all: notebook::Cells =
        decode(ctx, notebook::Call(&mut ctx, h).run_all().unwrap());
    let attempts: Vec<_> = all.runs.iter().map(|r| (r.cell, r.tier)).collect();
    assert_eq!(attempts, [(0, 0), (1, 0), (2, 2)]);
    assert_eq!(notebook::Call(&mut ctx, h).result(3), Err(Error::Invalid));
    notebook::Call(&mut ctx, h).restart().unwrap();
    let second: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(second.result.tier, 2);
    assert!(second.result.diagnostics.contains("unknown name"));
    ops::shut(ctx, &[list, h]);
}

#[test]
fn run_all_stops_after_a_shown_result_error() {
    let rig = Rig::new("notebook-all-err");
    rig.file(
        "demo.fipe",
        concat!(
            "failure: Result<I64, String> = Err \"failed\"\n",
            "failure\n# %%\n2 + 2\n",
        )
        .as_bytes(),
    );
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let (_, h) = open(ctx, &format!("/self/notebook/{name}"));
    let all: notebook::Cells =
        decode(ctx, notebook::Call(&mut ctx, h).run_all().unwrap());
    assert_eq!(
        all.runs.iter().map(|r| (r.cell, r.tier)).collect::<Vec<_>>(),
        [(0, 1)],
    );
    assert_eq!(notebook::Call(&mut ctx, h).result(1), Err(Error::Invalid));
    ops::shut(ctx, &[list, h]);
}

#[test]
fn reset_refuses_old_notebook_and_executor_replies_as_stale() {
    let rig = Rig::new("notebook-reset-replies");
    rig.file("demo.fipe", b"kept = 40\n");
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let surface = ops::where_is(ctx, draft).unwrap();
    let (_, notebook) = open(ctx, "/self/notebook/0");
    let executor = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let executor = ctx.open(executor, Rights::WRITE).unwrap();
    let reply = notebook::Call(&mut ctx, notebook).run(0).unwrap();
    let held = ctx.open(reply, Rights::READ).unwrap();
    assert!(ops::read(ctx, held, 0, 8).is_ok());
    let old = exec::Call(&mut ctx, executor)
        .line(exec::Line {
            surface: surface.clone(),
            label: "old-session".into(),
            text: "kept + 2".into(),
        })
        .unwrap();
    let old = ctx.open(old, Rights::READ).unwrap();
    notebook::Call(&mut ctx, notebook).restart().unwrap();
    assert_eq!(ops::read(ctx, held, 0, 8), Err(Error::Stale));
    assert_eq!(ops::read(ctx, held, 8, 8), Err(Error::Stale));
    assert_eq!(ops::read(ctx, old, 0, 8), Err(Error::Stale));
    assert_eq!(
        notebook::Call(&mut ctx, notebook).result(0),
        Err(Error::Invalid)
    );
    let fresh = exec::Call(&mut ctx, executor)
        .line(exec::Line {
            surface,
            label: "fresh-session".into(),
            text: "kept + 2".into(),
        })
        .unwrap();
    let fresh: exec::LineResult = decode(ctx, fresh);
    assert!(fresh.diagnostics.contains("unknown name"), "{fresh:?}");
    let run: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, notebook).run(0).unwrap());
    assert_eq!(run.result.tier, 0);
    assert_eq!(ops::read(ctx, held, 0, 8), Err(Error::Stale));
    assert_eq!(ops::read(ctx, old, 0, 8), Err(Error::Stale));
    ops::shut(ctx, &[held, old, executor, notebook, list]);
}

#[test]
fn runtime_snapshot_uses_exact_fault_bytes_and_clears_on_clean_rerun_or_reset()
{
    let rig = Rig::new("notebook-runtime-snapshot");
    let text = "40\n# %%\ncat /module/fs/root/target\n";
    rig.file("demo.fipe", text.as_bytes());
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let (_, h) = open(ctx, "/self/notebook/0");
    let _: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(0).unwrap());
    let failed: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(failed.result.tier, 2, "{failed:?}");
    let snapshot = runtime_snapshot(ctx);
    assert_eq!(snapshot.version, generation(ctx, draft));
    let [record] = snapshot.records.as_slice() else {
        panic!("expected the runtime fault: {snapshot:?}");
    };
    assert_eq!(record.source, "fipe.run");
    assert_eq!(record.severity, 1);
    let said = "host: coreutils.cat: /module/fs/root/target is missing";
    assert_eq!(record.message, said);
    let from = usize::try_from(record.from).unwrap();
    let to = usize::try_from(record.to).unwrap();
    assert_eq!(&text[from..to], "cat /module/fs/root/target");
    rig.file("target", b"loaded\n");
    let clean: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(clean.result.tier, 0, "{clean:?}");
    assert_eq!(runtime_snapshot(ctx).records, []);
    assert_eq!(generation(ctx, draft), snapshot.version);
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(runtime_snapshot(ctx).records, []);
    ops::shut(ctx, &[h, list]);
}

#[test]
fn runtime_faults_retire_when_the_cell_moves_and_do_not_return_on_restore() {
    let rig = Rig::new("notebook-runtime-stale");
    let text = "40\n# %%\ncat /module/fs/root/target\n";
    rig.file("demo.fipe", text.as_bytes());
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let dh = ctx.open(draft, Rights::WRITE).unwrap();
    let (_, h) = open(ctx, "/self/notebook/0");
    let _: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    let old = runtime_snapshot(ctx);
    assert!(old.records.iter().any(|r| r.source == "fipe.run"));
    reovim_text_api::text::Call(&mut ctx, dh)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: 2,
            text: "41".into(),
        })
        .unwrap();
    let kept = runtime_snapshot(ctx);
    assert_ne!(kept.version, old.version);
    assert_eq!(kept.records, old.records);
    reovim_text_api::text::Call(&mut ctx, dh)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: 0,
            text: "0\n".into(),
        })
        .unwrap();
    assert_eq!(runtime_snapshot(ctx).records, []);
    reovim_text_api::text::Call(&mut ctx, dh)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: text.len() as u64 + 2,
            text: text.into(),
        })
        .unwrap();
    assert_eq!(runtime_snapshot(ctx).records, []);
    let _: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(runtime_snapshot(ctx).records, old.records);
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(runtime_snapshot(ctx).records, []);
    ops::shut(ctx, &[h, dh, list]);
}

#[test]
fn a_cell_that_edits_its_captured_buffer_cannot_publish_the_old_result() {
    let rig = Rig::new("notebook-edit-in-run");
    rig.file("demo.fipe", b"\"42\" | put /self/dev/buffers/0\n");
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let (_, list) = open(ctx, "/self/dev/buffers");
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, list).open(file).unwrap();
    let (_, h) = open(ctx, "/self/notebook/0");
    assert_eq!(notebook::Call(&mut ctx, h).run(0), Err(Error::Stale));
    assert_eq!(ops::bytes(ctx, draft).unwrap(), b"42");
    assert_eq!(notebook::Call(&mut ctx, h).result(0), Err(Error::Invalid));
    assert_eq!(runtime_snapshot(ctx).records, []);
    ops::shut(ctx, &[h, list]);
}

#[test]
fn a_remote_reads_run_output_and_reset_fences_its_partly_read_reply() {
    let rig = Rig::new("notebook-remote-reset");
    rig.file(
        "remote.fipe",
        b"# %%\nkept = 40\n# %%\nkept + 2\n# %%\ncat /module/fs/root/missing\n",
    );
    let host = rig.utilities();
    load(&host);
    let own = host.own();
    let mut local: &dyn Calls = &own;
    let (_, buffers_h) = open(local, "/self/dev/buffers");
    let file =
        cell::resolve(local, ROOT, "/module/fs/root/remote.fipe").unwrap();
    buffers::Call(&mut local, buffers_h).open(file).unwrap();
    let remote = rig.host();
    let own = remote.own();
    let mut ctx: &dyn Calls = &own;
    let path = "/session/1/client/1/self/notebook/0";
    let (_, h) = open(ctx, path);
    let first: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(0).unwrap());
    assert_eq!(first.result.tier, 0);
    let result = notebook::Call(&mut ctx, h).run(1).unwrap();
    let result_h = ctx.open(result, Rights::READ).unwrap();
    let prefix = ops::read(ctx, result_h, 0, 1).unwrap();
    assert_eq!(prefix, 1_u64.to_le_bytes()[..1]);
    let current: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).result(1).unwrap());
    assert_eq!(current.result.output, b"42\n");
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(ops::read(ctx, result_h, 1, 32), Err(Error::Stale));
    let fresh: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(1).unwrap());
    assert_eq!(fresh.result.tier, 2);
    assert!(fresh.result.diagnostics.contains("kept"));
    let failed: notebook::Run =
        decode(ctx, notebook::Call(&mut ctx, h).run(2).unwrap());
    assert_eq!(failed.result.tier, 2);
    let rd = cell::resolve(ctx, ROOT, &format!("{path}/diagnostics")).unwrap();
    let snapshot_h = ctx.open(rd, Rights::READ).unwrap();
    let snapshot = diagnostics::Call(&mut ctx, snapshot_h).snapshot().unwrap();
    assert_eq!(snapshot.records[0].source, "fipe.run");
    ops::close(ctx, snapshot_h).unwrap();
    ops::close(ctx, result_h).unwrap();
    ops::close(ctx, h).unwrap();
}
