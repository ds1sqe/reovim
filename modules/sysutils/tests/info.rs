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

fn up(seconds: u64) -> String {
    let (hour, minute) = (seconds / 3600, seconds % 3600 / 60);
    format!("up {hour}h {minute}m {}s\n", seconds % 60)
}

#[test]
fn clock_and_uptime_follow_the_kernel_facts() {
    let rig = Rig::new("info-values");
    let host = common::host(&rig);
    let ctx = &host.own();
    let fact = |name: &str| {
        String::from_utf8(common::bytes(ctx, &format!("/sys/info/{name}")))
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let before = fact("time");
    let shown = text(ctx, "date");
    let after = fact("time");
    assert!(shown >= civil(before) && shown <= civil(after), "{shown}");
    let seconds = || fact("uptime") / 1_000_000_000;
    let before = seconds();
    let shown = text(ctx, "uptime");
    let mut between = before..=seconds();
    assert!(between.any(|at| shown == up(at)), "{shown}");
    for name in ["date", "uptime"] {
        assert_eq!(line(ctx, &format!("{name} 1")).tier, 2);
    }
}
