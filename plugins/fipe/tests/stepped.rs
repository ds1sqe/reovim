//! The public execution resource observes owner-ticked work.

use reovim_client_api::{exec, execution};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_fipe::Fipe;
use reovim_sdk::{cell, decode, ops, walk::ROOT};

fn start(ctx: &dyn Calls, text: &str) -> Rd {
    start_on(ctx, "/self/fipe", text)
}

fn start_on(mut ctx: &dyn Calls, surface: &str, text: &str) -> Rd {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let run = exec::Call(&mut ctx, h)
        .start(exec::Line {
            surface: surface.into(),
            label: String::new(),
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    run
}

fn state(mut ctx: &dyn Calls, rd: Rd) -> Result<execution::State, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let state = execution::Call(&mut ctx, h).state();
    ops::close(ctx, h)?;
    state
}

fn result(mut ctx: &dyn Calls, rd: Rd) -> Result<exec::LineResult, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result = execution::Call(&mut ctx, h).result();
    ops::close(ctx, h)?;
    decode(&ops::bytes(ctx, result?)?)
}

#[test]
fn observations_do_not_advance_and_interrupt_preserves_prior_names() {
    let rig = reovim_rig::Rig::new("stepped-interrupt");
    let host = rig.host();
    let service = Fipe::new();
    let booted = service.booted();
    let module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let ctx = host.calls(module);
    let rd = start(&ctx, "kept = 40");
    assert_eq!(state(&ctx, rd).unwrap().phase, "queued");
    assert!(service.tick(&ctx, || false).unwrap());
    assert_eq!(state(&ctx, rd).unwrap().phase, "queued");
    assert_eq!(result(&ctx, rd), Err(Error::Busy));
    assert_eq!(state(&ctx, rd).unwrap().steps, 0);
    assert!(!service.tick(&ctx, || true).unwrap());
    assert_eq!(result(&ctx, rd).unwrap().tier, 0);
    let rd = start(
        &ctx,
        concat!(
            "discarded = 9\n",
            "loop: I64 -> I64 = n => loop (n + 1)\nloop 0",
        ),
    );
    assert!(service.tick(&ctx, || true).unwrap());
    let first = state(&ctx, rd).unwrap();
    assert_eq!(first.phase, "running");
    assert!(first.steps > 0);
    assert_eq!(state(&ctx, rd).unwrap(), first);
    assert!(service.tick(&ctx, || true).unwrap());
    assert!(state(&ctx, rd).unwrap().steps > first.steps);
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    execution::Call(&mut calls, h).interrupt().unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(state(&ctx, rd).unwrap().phase, "interrupted");
    assert_eq!(result(&ctx, rd).unwrap().fault, "interrupted");
    assert!(!service.tick(&ctx, || true).unwrap());
    let next = start(&ctx, "kept + 2");
    assert!(!service.tick(&ctx, || true).unwrap());
    assert_eq!(result(&ctx, next).unwrap().output, b"42\n");
    let next = start(&ctx, "discarded");
    assert!(!service.tick(&ctx, || true).unwrap());
    assert!(result(&ctx, next).unwrap().diagnostics.contains("unknown name"));
}

#[test]
fn owner_requests_complete_and_reset_fences_results() {
    let rig = reovim_rig::Rig::new("stepped-host-reset");
    let host = rig.host();
    let service = Fipe::new();
    let booted = service.booted();
    let module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let ctx = host.calls(module);
    let rd = start(
        &ctx,
        "use text.open\ntext.open.new (text.open.at /module/text/open)",
    );
    for _ in 0..100 {
        if !service.tick(&ctx, || true).unwrap() {
            break;
        }
    }
    assert_eq!(result(&ctx, rd).unwrap().tier, 0);
    let rd = start(&ctx, "loop: I64 -> I64 = n => loop (n + 1)\nloop 0");
    service.tick(&ctx, || true).unwrap();
    let exec = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(exec, Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    exec::Call(&mut calls, h).restart("/self/fipe".into()).unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(state(&ctx, rd), Err(Error::Stale));
    assert_eq!(result(&ctx, rd), Err(Error::Stale));
    assert!(!service.tick(&ctx, || true).unwrap());
    let next = start(&ctx, "6 * 7");
    service.tick(&ctx, || true).unwrap();
    assert_eq!(result(&ctx, next).unwrap().output, b"42\n");
}

#[test]
fn reset_from_a_host_request_cannot_restore_the_leased_executor() {
    let rig = reovim_rig::Rig::new("stepped-reentrant-reset");
    let host = rig.host();
    let service = Fipe::new();
    let booted = service.booted();
    let module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let ctx = host.calls(module);
    let rd = start(
        &ctx,
        concat!(
            "use client.exec\n",
            "discarded = 9\n",
            "exec.restart (exec.at /self/fipe/exec) \"/self/fipe\"\n",
            "99",
        ),
    );
    assert!(!service.tick(&ctx, || true).unwrap());
    assert_eq!(state(&ctx, rd), Err(Error::Stale));
    assert_eq!(result(&ctx, rd), Err(Error::Stale));
    let next = start(&ctx, "discarded");
    service.tick(&ctx, || true).unwrap();
    assert!(result(&ctx, next).unwrap().diagnostics.contains("unknown name"));
    let next = start(&ctx, "6 * 7");
    service.tick(&ctx, || true).unwrap();
    assert_eq!(result(&ctx, next).unwrap().output, b"42\n");
}

#[test]
fn one_global_tick_shares_its_budget_between_ready_surfaces() {
    let rig = reovim_rig::Rig::new("stepped-fairness");
    let host = rig.host();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let service = Fipe::new();
    let booted = service.booted();
    let module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let ctx = host.calls(module);
    let source = "loop: I64 -> I64 = n => loop (n + 1)\nloop 0";
    let first = start(&ctx, source);
    let second = start_on(&ctx, "/self/term", source);
    assert!(service.tick(&ctx, || true).unwrap());
    let a = state(&ctx, first).unwrap();
    let b = state(&ctx, second).unwrap();
    assert_eq!(a.phase, "running");
    assert_eq!(b.phase, "running");
    assert!(a.steps > 0 && b.steps > 0);
    assert!(a.steps + b.steps <= 128);
    host.unload("fipe").unwrap();
    assert!(!service.tick(&ctx, || true).unwrap());
}
