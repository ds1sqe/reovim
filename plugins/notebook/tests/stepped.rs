//! Owner ticks publish an execution only into the current draft epoch.

use reovim_client::dev::{self, Clip};
use reovim_client_api::{buffers, draft, execution, looks, notebook};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

#[test]
fn running_interrupt_next_cell_and_reset_use_the_public_resources() {
    let rig = reovim_rig::Rig::new("notebook-stepped");
    rig.file(
        "note.fipe",
        concat!(
            "kept = 40\n# %%\n",
            "discarded = 9\nloop: I64 -> I64 = n => loop (n + 1)\nloop 0\n",
            "# %%\nkept + 2\n",
        )
        .as_bytes(),
    );
    let host = rig.host();
    let fipe = reovim_plugin_fipe::Fipe::new();
    let booted = fipe.booted();
    let fipe_module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let notebook = reovim_plugin_notebook::Notebook::new();
    let booted = notebook.booted();
    let notebook_module =
        host.load("notebook", booted.module, booted.drivers).unwrap();
    dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
        .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let buffers = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(buffers, Rights::WRITE).unwrap();
    let resource =
        cell::resolve(ctx, ROOT, "/module/fs/root/note.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, h).open(resource).unwrap();
    ops::close(ctx, h).unwrap();
    let draft_h = ctx.open(draft, Rights::READ).unwrap();
    let generation = draft::Call(&mut ctx, draft_h).generation().unwrap();
    ops::close(ctx, draft_h).unwrap();
    let node = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
    let h = ctx.open(node, Rights::READ.union(Rights::WRITE)).unwrap();
    let tick = || {
        fipe.tick(&host.calls(fipe_module), || true).unwrap();
        notebook.tick(&host.calls(notebook_module));
    };
    let first = notebook::Call(&mut ctx, h).start(0).unwrap();
    let observer = ctx.open(first, Rights::READ).unwrap();
    assert_eq!(execution::Call(&mut ctx, observer).result(), Err(Error::Busy));
    tick();
    let reply = execution::Call(&mut ctx, observer).result().unwrap();
    let run: notebook::Run = decode(&ops::bytes(ctx, reply).unwrap()).unwrap();
    assert_eq!(run.result.tier, 0);
    ops::close(ctx, observer).unwrap();
    let running = notebook::Call(&mut ctx, h).start(1).unwrap();
    tick();
    let observer =
        ctx.open(running, Rights::READ.union(Rights::WRITE)).unwrap();
    let state = execution::Call(&mut ctx, observer).state().unwrap();
    assert_eq!(state.phase, "running");
    assert!(state.steps > 0);
    assert_eq!(execution::Call(&mut ctx, observer).state().unwrap(), state);
    running_output(ctx);
    execution::Call(&mut ctx, observer).interrupt().unwrap();
    tick();
    let reply = execution::Call(&mut ctx, observer).result().unwrap();
    let run: notebook::Run = decode(&ops::bytes(ctx, reply).unwrap()).unwrap();
    assert_eq!(run.result.fault, "interrupted");
    ops::close(ctx, observer).unwrap();
    let next = notebook::Call(&mut ctx, h).start(2).unwrap();
    tick();
    let observer = ctx.open(next, Rights::READ).unwrap();
    let reply = execution::Call(&mut ctx, observer).result().unwrap();
    let run: notebook::Run = decode(&ops::bytes(ctx, reply).unwrap()).unwrap();
    assert_eq!(run.result.output, b"42\n");
    let retained = execution::Call(&mut ctx, observer).result().unwrap();
    let retained = ctx.open(retained, Rights::READ).unwrap();
    ops::read(ctx, retained, 0, 1).unwrap();
    ops::close(ctx, observer).unwrap();
    let running = notebook::Call(&mut ctx, h).start(1).unwrap();
    tick();
    let observer = ctx.open(running, Rights::READ).unwrap();
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(ops::read(ctx, retained, 1, 8), Err(Error::Stale));
    ops::close(ctx, retained).unwrap();
    assert_eq!(execution::Call(&mut ctx, observer).state(), Err(Error::Stale));
    assert_eq!(execution::Call(&mut ctx, observer).result(), Err(Error::Stale));
    tick();
    assert_eq!(ops::bytes(ctx, draft).unwrap(), rig.disk("note.fipe"));
    let draft_h = ctx.open(draft, Rights::READ).unwrap();
    assert_eq!(
        draft::Call(&mut ctx, draft_h).generation().unwrap(),
        generation
    );
    ops::close(ctx, draft_h).unwrap();
    ops::close(ctx, observer).unwrap();
    current_cell(
        ctx,
        &notebook,
        &host.calls(notebook_module),
        &host,
        h,
        draft,
        || {
            fipe.tick(&host.calls(fipe_module), || true).unwrap();
        },
    );
    ops::close(ctx, h).unwrap();
}

fn current_cell(
    mut ctx: &dyn Calls,
    notebook: &reovim_plugin_notebook::Notebook,
    owner: &dyn Calls,
    host: &reovim_client::Host,
    h: reovim_kernel_interface::Handle,
    draft: reovim_kernel_interface::Rd,
    advance: impl Fn(),
) {
    let draft_h = ctx.open(draft, Rights::READ.union(Rights::WRITE)).unwrap();
    let changed = notebook::Call(&mut ctx, h).start(0).unwrap();
    advance();
    reovim_text_api::text::Call(&mut ctx, draft_h)
        .replace(reovim_text_api::text::Edit {
            at: 7,
            len: 2,
            text: "41".into(),
        })
        .unwrap();
    let looks = cell::resolve(ctx, ROOT, "/self/notebook/0/looks").unwrap();
    let watch = ops::watch(ctx, looks).unwrap();
    let (_, cursor) = host.events(0);
    notebook.tick(owner);
    let (events, _) = host.events(cursor);
    ops::close(ctx, watch).unwrap();
    assert!(events.iter().any(|event| event.rd == looks
        && event.kind == reovim_kernel_interface::Kind::Modify));
    let observation = ctx.open(changed, Rights::READ).unwrap();
    assert_eq!(
        execution::Call(&mut ctx, observation).result(),
        Err(Error::Stale)
    );
    assert_eq!(notebook::Call(&mut ctx, h).result(0), Err(Error::Invalid));
    ops::close(ctx, observation).unwrap();
    let unchanged = notebook::Call(&mut ctx, h).start(0).unwrap();
    advance();
    let captured = draft::Call(&mut ctx, draft_h).generation().unwrap();
    let end = ops::bytes(ctx, draft).unwrap().len() as u64;
    reovim_text_api::text::Call(&mut ctx, draft_h)
        .replace(reovim_text_api::text::Edit {
            at: end,
            len: 0,
            text: "// later edit\n".into(),
        })
        .unwrap();
    notebook.tick(owner);
    let observation = ctx.open(unchanged, Rights::READ).unwrap();
    let reply = execution::Call(&mut ctx, observation).result().unwrap();
    let run: notebook::Run = decode(&ops::bytes(ctx, reply).unwrap()).unwrap();
    assert_eq!(run.result.tier, 0);
    assert_eq!(run.generation, captured);
    assert!(draft::Call(&mut ctx, draft_h).generation().unwrap() > captured);
    ops::close(ctx, observation).unwrap();
    ops::close(ctx, draft_h).unwrap();
}

fn running_output(mut ctx: &dyn Calls) {
    let view = cell::resolve(ctx, ROOT, "/self/notebook/0/looks").unwrap();
    let view_h = ctx.open(view, Rights::READ).unwrap();
    let lines = looks::Call(&mut ctx, view_h)
        .lines(looks::Range {
            window: reovim_client_api::NONE,
            from: 0,
            to: u64::MAX,
        })
        .unwrap();
    assert!(lines.iter().any(|line| line.text == "[running]"));
    ops::close(ctx, view_h).unwrap();
}
