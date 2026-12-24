use super::{Host, Rig, Tui, editor, frame, install, native, subprocess};
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_sdk::ops;
use reovim_syntax_api::view;

const SOURCE: &str = include_str!("role.rs");

#[test]
fn native_language_role_queries() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("role::native_language_role_queries", &install());
        return;
    }
    let rig = Rig::new("language-role");
    rig.file("role.rs", SOURCE.as_bytes());
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "role.rs");
    frame(&mut tui);
    let own = host.own();
    let syntax = ops::lookup(&own, tui.over().unwrap(), "syntax").unwrap();
    let held = own.open(syntax, Rights::READ).unwrap();
    for width in [4, 2] {
        let (folds, indent) = queries(&host, &mut tui, held, width);
        let (function, _) = SOURCE.split_once("\ntype Alias").unwrap();
        assert!(
            folds
                .items
                .contains(&view::Fold { at: 0, len: function.len() as u64 })
        );
        assert_eq!(indent.columns, i64::from(width));
        assert_eq!(folds.generation, indent.generation);
        println!("language role width={width}: {folds:?} {indent:?}");
    }
    ops::close(&own, held).unwrap();
}

fn queries(
    host: &Host,
    tui: &mut Tui,
    held: Handle,
    width: u32,
) -> (view::Folds, view::Indent) {
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        let own = host.own();
        let mut ctx: &dyn Calls = &own;
        let folds = view::Call(&mut ctx, held)
            .folds(view::Range { from: 0, to: SOURCE.len() as u64 });
        let indent = view::Call(&mut ctx, held).indent(view::IndentAt {
            line: 1,
            width,
            tabstop: 8,
        });
        match (folds, indent) {
            (Ok(folds), Ok(indent)) => return (folds, indent),
            (Err(Error::Busy), _) | (_, Err(Error::Busy)) => {}
            other => panic!("Language public query failed: {other:?}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        tui.tick().unwrap();
        frame(tui);
    }
    panic!("Language public queries did not settle");
}
