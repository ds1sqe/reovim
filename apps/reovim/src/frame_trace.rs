//! Opt-in causal timing for the bare, same-thread editor's frame.
//! Public syntax counters bracket one frame; no timestamp joins or file sink.

use reovim_client::present::FrameTrace;
use reovim_client::{Host, Rd};
use reovim_client_tui::{FrameTiming, Tui};
use reovim_host::clock;
use reovim_kernel_interface::Error;
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};

use crate::Fail;

#[derive(Clone, Copy)]
pub struct Trace {
    perf: Rd,
}

pub struct Started {
    trace: Trace,
    observer: [u64; 2],
    slices: [u64; 2],
    frame: [u64; 2],
}

pub struct Constructed {
    start: Started,
    frame: [u64; 2],
    handoff: [u64; 2],
}

pub fn stamp() -> Option<[u64; 2]> {
    let wall = clock::monotonic();
    clock::thread_cpu().ok().map(|cpu| [wall, cpu])
}

fn checked_stamp() -> Result<[u64; 2], Fail> {
    stamp().ok_or_else(|| Fail::Cli("frame trace clock unavailable".into()))
}

fn elapsed(from: [u64; 2], to: [u64; 2]) -> Result<[u64; 2], Fail> {
    let wall = to[0].checked_sub(from[0]);
    let cpu = to[1].checked_sub(from[1]);
    wall.zip(cpu)
        .map(Into::into)
        .ok_or_else(|| Fail::Cli("frame trace clock regressed".into()))
}

impl Trace {
    pub fn open(host: &Host, tui: &mut Tui) -> Result<Option<Self>, Fail> {
        if std::env::var("REOVIM_PERF_FRAME_TRACE").as_deref() != Ok("1") {
            return Ok(None);
        }
        let mode = std::env::var("REOVIM_PERF_PROBES");
        if !matches!(mode.as_deref(), Ok("all")) {
            return Err(Fail::Cli("frame trace requires all probes".into()));
        }
        checked_stamp()?;
        let perf = cell::resolve(&host.own(), ROOT, "/module/syntax/perf")?;
        let trace = Self { perf };
        trace.slices(host)?;
        tui.trace_frames(stamp, markdown_looks(host, tui.over())?);
        Ok(Some(trace))
    }

    fn slices(self, host: &Host) -> Result<[u64; 2], Fail> {
        let bytes = ops::bytes(&host.own(), self.perf)?;
        let text = core::str::from_utf8(&bytes)
            .map_err(|_| Fail::Cli("invalid frame trace counters".into()))?;
        let field = |name: &str| -> Result<u64, Fail> {
            text.lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(key, _)| *key == name)
                .and_then(|(_, value)| value.parse().ok())
                .ok_or_else(|| Fail::Cli(format!("trace missing {name}")))
        };
        if field("clock_failures")? != 0 || field("slice.trace_enabled")? != 1 {
            return Err(Fail::Cli("syntax trace clock unavailable".into()));
        }
        Ok([field("slice.total_ns")?, field("slice.cpu_total_ns")?])
    }

    pub fn start(self, host: &Host) -> Result<Started, Fail> {
        let observer = checked_stamp()?;
        let slices = self.slices(host)?;
        Ok(Started { trace: self, observer, slices, frame: checked_stamp()? })
    }
}

fn markdown_looks(host: &Host, draft: Option<Rd>) -> Result<Rd, Error> {
    let Some(draft) = draft else { return Ok(Rd::NONE) };
    let own = host.own();
    let Some(name) = ops::info(&own, draft)?.name else { return Ok(Rd::NONE) };
    let decoration = cell::resolve(&own, ROOT, "/self/markdown")
        .and_then(|home| ops::lookup(&own, home, &name));
    match decoration {
        Ok(rd) => ops::lookup(&own, rd, "looks"),
        Err(Error::Invalid) => Ok(Rd::NONE),
        Err(error) => Err(error),
    }
}

impl Started {
    pub fn constructed(self) -> Result<Constructed, Fail> {
        let frame = elapsed(self.frame, checked_stamp()?)?;
        Ok(Constructed { start: self, frame, handoff: checked_stamp()? })
    }
}

impl Constructed {
    pub fn finish(self, host: &Host, tui: &Tui) -> Result<(), Fail> {
        let handoff = elapsed(self.handoff, checked_stamp()?)?;
        let FrameTiming { tokens, looks } = tui
            .frame_timing()
            .ok_or_else(|| Fail::Cli("TUI trace clock unavailable".into()))?;
        let start = self.start;
        let slices = elapsed(start.slices, start.trace.slices(host)?)?;
        let overall = elapsed(start.observer, checked_stamp()?)?;
        let wall = self.frame[0].checked_add(handoff[0]);
        let cpu = self.frame[1].checked_add(handoff[1]);
        let service = wall
            .zip(cpu)
            .map(Into::into)
            .ok_or_else(|| Fail::Cli("frame trace duration overflow".into()))?;
        let observer = elapsed(service, overall)?;
        host.observe_frame_trace(FrameTrace {
            frame_cpu: self.frame[1],
            handoff_cpu: handoff[1],
            tokens,
            looks,
            slices,
            observer,
        })?;
        Ok(())
    }
}
