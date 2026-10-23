//! The typed surface uses the language's declarations and one Session.
mod common;
use common::{host, result, typed};
use reovim_client_sh::Shell;
use reovim_rig::Rig;

#[test]
fn parameter_fact_and_readonly_system_cells_keep_their_rights() {
    let rig = Rig::new("sh-system-cells");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    assert_eq!(typed(ctx, &mut shell, "cat /sys/loglevel"), "info");
    assert_eq!(result(ctx, "\"debug\" | put /sys/loglevel").tier, 0);
    assert_eq!(typed(ctx, &mut shell, "cat /sys/loglevel"), "debug");
    assert_eq!(result(ctx, "\"bad\" | put /sys/loglevel").tier, 2);
    assert_eq!(typed(ctx, &mut shell, "cat /sys/loglevel"), "debug");
    assert_eq!(result(ctx, "\"4096\" | put /sys/limit/log_ring").tier, 0);
    for path in ["/sys/info/time", "/sys/info/mem", "/sys/core"] {
        assert_eq!(result(ctx, &format!("cat {path}")).tier, 0);
        assert_eq!(result(ctx, &format!("\"bad\" | put {path}")).tier, 2);
    }
}
