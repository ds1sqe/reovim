//! Theme replacement through the public Client resource.

use reovim_client::{Host, dev};
use reovim_client_api::chrome::theme;
use reovim_kernel_interface::{Calls, Error, Kind, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{decode, look, ops};
use std::rc::Rc;

fn client(rig: &Rig) -> (Rc<Host>, Rd) {
    let host = rig.host();
    let dev = dev::boot(
        &host,
        Box::new(|_| None),
        dev::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let rd = ops::lookup(&host.own(), dev, "theme").unwrap();
    (host, rd)
}

fn value(name: &str, style: u64) -> theme::Theme {
    theme::Theme {
        name: "custom".into(),
        meanings: vec![theme::Entry { name: name.into(), style }],
        captures: Vec::new(),
    }
}

#[test]
fn replacement_notifies_only_an_actual_change_and_stays_client_local() {
    let rig = Rig::new("theme-isolation");
    let (host, rd) = client(&rig);
    let (other, there) = client(&rig);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
    let watch = ops::watch(ctx, rd).unwrap();
    let (_, before) = host.events(0);
    let changed = value("number", look::fg(look::DEFAULT));
    theme::Call(&mut ctx, h).set(changed.clone()).unwrap();
    assert_eq!(theme::Call(&mut ctx, h).current().unwrap(), changed);
    let (events, cursor) = host.events(before);
    assert!(events.iter().any(|e| e.rd == rd && e.kind == Kind::Modify));
    theme::Call(&mut ctx, h).set(changed).unwrap();
    let (events, _) = host.events(cursor);
    assert!(!events.iter().any(|e| e.rd == rd && e.kind == Kind::Modify));
    let elsewhere = other.own();
    let mut calls: &dyn Calls = &elsewhere;
    let held = calls.open(there, Rights::READ).unwrap();
    assert_eq!(
        theme::Call(&mut calls, held).current().unwrap().name,
        "default"
    );
    ops::shut(ctx, &[h, watch]);
    ops::close(calls, held).unwrap();
}

#[test]
fn refused_replacements_preserve_the_complete_current_data() {
    let rig = Rig::new("theme-validation");
    let (host, rd) = client(&rig);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
    let accepted = value("number", look::BOLD);
    theme::Call(&mut ctx, h).set(accepted.clone()).unwrap();
    let mut duplicate = accepted.clone();
    duplicate.meanings.push(duplicate.meanings[0].clone());
    let mut captures = accepted.clone();
    captures.captures = vec![
        theme::Entry { name: "keyword".into(), style: look::BOLD },
        theme::Entry { name: "keyword".into(), style: 0 },
    ];
    let mut named = accepted.clone();
    named.name = "bad\nname".into();
    for bad in [
        value("unknown", 0),
        value("number", look::HIDDEN),
        value("marker", 0),
        value("number", 1 << 11),
        value("number", look::fg(look::DEFAULT | 1)),
        duplicate,
        captures,
        named,
    ] {
        assert_eq!(theme::Call(&mut ctx, h).set(bad), Err(Error::Invalid));
        assert_eq!(theme::Call(&mut ctx, h).current().unwrap(), accepted);
    }
    ops::close(ctx, h).unwrap();
}

#[test]
fn presets_are_read_only_and_reset_the_complete_current_data() {
    let rig = Rig::new("theme-presets");
    let (host, rd) = client(&rig);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
    let preset = ops::lookup(ctx, rd, "alternate").unwrap();
    assert_eq!(ctx.open(preset, Rights::WRITE), Err(Error::Denied));
    let alternate: theme::Theme =
        decode(&ops::bytes(ctx, preset).unwrap()).unwrap();
    theme::Call(&mut ctx, h).set(alternate).unwrap();
    let default = ops::lookup(ctx, rd, "default").unwrap();
    let default: theme::Theme =
        decode(&ops::bytes(ctx, default).unwrap()).unwrap();
    theme::Call(&mut ctx, h).set(default.clone()).unwrap();
    assert_eq!(theme::Call(&mut ctx, h).current().unwrap(), default);
    let read = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(
        theme::Call(&mut ctx, read).set(value("number", 0)),
        Err(Error::Denied)
    );
    ops::shut(ctx, &[h, read]);
}
