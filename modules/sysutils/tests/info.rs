//! Clock values render from the kernel's own facts.
mod common;
use common::{line, text};
use reovim_rig::Rig;

fn civil(nanos: u64) -> String {
    let at = reovim_sdk::date::civil(nanos);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}\n",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}
#[test]
fn clock_and_uptime_follow_the_kernel_facts() {
    let rig = Rig::new("info-values");
    let host = common::host(&rig);
    let ctx = &host.own();
    let fact = || {
        String::from_utf8(common::bytes(ctx, "/sys/info/time"))
            .unwrap()
            .parse()
            .unwrap()
    };
    let before = fact();
    let shown = text(ctx, "date");
    let after = fact();
    assert!(shown >= civil(before) && shown <= civil(after), "{shown}");
    let first = text(ctx, "uptime");
    assert_eq!(first, "up 0h 0m 0s\n");
    assert!(text(ctx, "uptime") >= first);
    for name in ["date", "uptime"] {
        assert_eq!(line(ctx, &format!("{name} 1")).tier, 2);
    }
}
