//! Public directory observer: socket, source Resource path, pattern, turns.
//! A turn limit cancels by closing the last root reader; zero drains to EOF.

use reovim_client::{Carrier, Client, Fault, Host};
use reovim_host::{clock, link};
use reovim_kernel_interface::{
    Calls, Error, Handle, Rights, wire::MAX_FRAME_BYTES,
};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_search_api::{directory_progress, entries, search};
use std::thread::sleep;
use std::time::Duration;

struct Remote {
    link: link::Link,
}

impl Carrier for Remote {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        link::send(&self.link, bytes, MAX_FRAME_BYTES)
            .map_err(|_| Fault::Carrier)?;
        link::recv(&self.link, MAX_FRAME_BYTES).map_err(|_| Fault::Carrier)
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [socket, path, pattern, turns] = args.as_slice() else {
        return Err("usage: observe SOCKET RESOURCE PATTERN TURNS".into());
    };
    let turns: u64 = turns.parse().map_err(|_| "invalid turn count")?;
    let link = link::open(socket).map_err(|error| format!("{error:?}"))?;
    let client = Client::connect(
        Box::new(Remote { link }),
        Vec::new(),
        None,
        clock::now,
    )
    .map_err(|error| format!("{error:?}"))?;
    let host = Host::over(client, clock::now);
    observe(&host.own(), path, pattern, turns).map_err(|e| format!("{e:?}"))
}

fn observe(
    mut ctx: &dyn Calls,
    path: &str,
    pattern: &str,
    turns: u64,
) -> Result<(), Error> {
    let source = cell::resolve(ctx, ROOT, path)?;
    let api = cell::resolve(ctx, ROOT, "/module/search/open")?;
    let h = ctx.open(api, Rights::WRITE)?;
    let view = search::Call(&mut ctx, h).open(search::Open {
        source,
        pattern: pattern.into(),
        ignorecase: false,
        smartcase: false,
        from: 0,
    });
    let _ = ops::close(ctx, h);
    let view = view?;
    let root = ctx.open(view, Rights::READ)?;
    println!("view rd={}", view.0);
    let result = stream(ctx, view, turns);
    let closed = ops::close(ctx, root);
    result.and(closed)
}

fn stream(
    ctx: &dyn Calls,
    view: reovim_kernel_interface::Rd,
    turns: u64,
) -> Result<(), Error> {
    let matches = ops::lookup(ctx, view, "matches")?;
    let progress = ops::lookup(ctx, view, "progress")?;
    if !ops::info(ctx, progress)?.apis.contains(&directory_progress::hash()) {
        return Err(Error::Unsupported);
    }
    let h = ctx.open(matches, Rights::READ)?;
    let result = drain(ctx, h, progress, turns);
    let _ = ops::close(ctx, h);
    result
}

fn drain(
    ctx: &dyn Calls,
    h: Handle,
    progress: reovim_kernel_interface::Rd,
    turns: u64,
) -> Result<(), Error> {
    let mut at = 0;
    let mut previous = Vec::new();
    for turn in 1u64.. {
        let (bytes, whole) = match ops::read(ctx, h, at, 65_520) {
            Ok(bytes) => {
                let whole = bytes.is_empty();
                (bytes, whole)
            }
            Err(Error::Busy) => (Vec::new(), false),
            Err(error) => return Err(error),
        };
        for m in entries(&bytes) {
            println!("match rd={} at={} len={}", m.over.0, m.at, m.len);
        }
        at += bytes.len() as u64;
        let bytes = ops::bytes(ctx, progress)?;
        if bytes != previous {
            let p: directory_progress::Progress = reovim_sdk::decode(&bytes)?;
            println!(
                "progress {}/{} matched={} skipped={} failed={}",
                p.done, p.total, p.matched, p.skipped, p.failed
            );
            previous = bytes;
        }
        if whole {
            println!("complete");
            return Ok(());
        }
        if turn == turns {
            println!("cancelled after {turn} turns");
            return Ok(());
        }
        sleep(Duration::from_millis(1));
    }
    Err(Error::Invalid)
}
