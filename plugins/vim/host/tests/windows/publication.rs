//! The command tree and per-window facts through real Client operations.

use std::collections::BTreeMap;

use super::{Calls, Error, Rd, Windows, cell, context, ops};
use reovim_kernel_interface::{Kind, Ty};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{
    dynamic::{self, Value},
    env,
};

fn home(it: &Windows, window: Rd) -> Rd {
    ops::parent(&it.host.own(), context(it, window).mode).unwrap()
}

fn children(ctx: &dyn Calls, dir: Rd) -> Vec<(String, Rd)> {
    ops::children(ctx, dir)
        .unwrap()
        .into_iter()
        .map(|rd| (ops::info(ctx, rd).unwrap().name.unwrap(), rd))
        .collect()
}

fn readings(
    ctx: &dyn Calls,
    home: Rd,
    name: &str,
) -> BTreeMap<String, Vec<u8>> {
    let root = ops::lookup(ctx, home, name).unwrap();
    children(ctx, root)
        .into_iter()
        .map(|(name, rd)| (name, ops::bytes(ctx, rd).unwrap()))
        .collect()
}

// Exercise the real value method even for commands that would close or
// replace the window. The invalid Ex range gives each one a safe response.
fn argument(ty: &Ty) -> Value {
    match ty {
        Ty::Record(_, fields) => Value::Record(
            fields.iter().map(|f| (f.name.clone(), argument(&f.ty))).collect(),
        ),
        Ty::Utf8(_) => Value::Utf8(String::new()),
        Ty::Bool => Value::Bool(false),
        Ty::U64 => Value::U64(1),
        _ => panic!("unexpected command argument {ty:?}"),
    }
}

fn dispatch(ctx: &dyn Calls, rd: Rd) -> Value {
    let (api, method) = ops::method(ctx, rd, "value").unwrap();
    let Ty::Record(_, fields) = &method.input else { panic!("request") };
    let input = Value::Record(
        fields
            .iter()
            .map(|f| {
                let value = if f.name == "surface" {
                    Value::Utf8("/self/vim".into())
                } else {
                    argument(&f.ty)
                };
                (f.name.clone(), value)
            })
            .collect(),
    );
    let input = dynamic::encode(&method.input, &input).unwrap();
    let output = ops::call(ctx, rd, api, &method, input).unwrap();
    dynamic::decode(&method.output, &output).unwrap()
}

fn check_commands(
    ctx: &dyn Calls,
    bin: Rd,
    visible: &[(String, Rd)],
    commands: &[(String, Rd)],
    check_dispatch: bool,
) {
    for ((name, private), (_, shared)) in visible.iter().zip(commands) {
        assert_eq!(ops::lookup(ctx, bin, name), Ok(*private));
        assert_eq!(ops::parent(ctx, *private), Ok(bin));
        let offered = ops::info(ctx, *private).unwrap();
        let original = ops::info(ctx, *shared).unwrap();
        assert_eq!(offered.flags, original.flags, "{name}");
        assert_eq!(offered.apis, original.apis, "{name}");
        if check_dispatch {
            let expected = dispatch(ctx, *shared);
            let refused =
                matches!(&expected, Value::Choice(word, _) if word == "Err");
            assert!(refused, "{name}: {expected:?}");
            assert_eq!(dispatch(ctx, *private), expected, "{name}");
        }
    }
}

#[test]
fn private_bin_publishes_on_demand_and_retires_with_its_window() {
    let it = Windows::new("window-command-publication");
    let ctx = it.host.own();
    let canonical = cell::resolve(&ctx, ROOT, "/self/vim/bin").unwrap();
    let commands = children(&ctx, canonical);
    let surface = ops::parent(&ctx, canonical).unwrap();
    let first = home(&it, it.first);
    it.typed("\"ayy");
    let registers = readings(&ctx, first, "registers");
    assert!(registers["a"].starts_with(b"alpha"));
    let options = readings(&ctx, first, "options");
    let mut old = it.first;
    let mut retired = Vec::new();
    for round in 0..8 {
        let window = it.split();
        let here = home(&it, window);
        let bin = ops::lookup(&ctx, here, "bin").unwrap();
        let watch = ops::watch(&ctx, bin).unwrap();
        let (_, cursor) = ops::since(&ctx, 0).unwrap();
        let name = &commands[0].0;
        if round % 2 == 0 {
            ops::lookup(&ctx, bin, name).unwrap();
        }
        let visible = children(&ctx, bin);
        let first_child = ops::lookup(&ctx, bin, name).unwrap();
        let (events, _) = ops::since(&ctx, cursor).unwrap();
        assert!(events.iter().any(|e| e.rd == bin && e.kind == Kind::Create));
        ops::close(&ctx, watch).unwrap();
        assert_eq!(visible[0].1, first_child);
        assert_eq!(
            visible.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            commands.iter().map(|(n, _)| n).collect::<Vec<_>>()
        );
        it.api(|call| call.close(old)).unwrap();
        for rd in retired {
            assert_eq!(ops::info(&ctx, rd), Err(Error::Invalid));
        }
        env::set(&ctx, surface, env::Level::Surface, "range", "999999,0")
            .unwrap();
        env::set(&ctx, surface, env::Level::Surface, "bang", "true").unwrap();
        check_commands(&ctx, bin, &visible, &commands, round < 2);
        assert_eq!(readings(&ctx, here, "options"), options);
        assert_eq!(readings(&ctx, here, "registers"), registers);
        retired = visible.iter().map(|(_, rd)| *rd).collect();
        retired.push(bin);
        old = window;
    }
}
