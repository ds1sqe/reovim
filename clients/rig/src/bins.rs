//! Typed command integration and stream-reading helpers for tests.

use reovim_client::{Calls, Client, Error, Fault, Handle, Rd, Rights};
use reovim_sdk::{decode, encode, ops};

/// Submit one line at an existing surface and decode its typed result.
///
/// ```ignore
/// let result = reovim_rig::bins::line(ctx, "/self/term", "ls /module")?;
/// assert_eq!(result.tier, 0);
/// ```
///
/// # Errors
/// Tree, call, result-cell read and decoding errors propagate.
pub fn line(
    ctx: &dyn Calls,
    surface: &str,
    text: &str,
) -> Result<reovim_client_api::exec::LineResult, Error> {
    use reovim_client_api::exec;
    let rd = reovim_sdk::cell::resolve(
        ctx,
        reovim_sdk::walk::ROOT,
        "/self/fipe/exec",
    )?;
    let out = ops::call(
        ctx,
        rd,
        exec::hash(),
        &exec::decl().methods[2],
        encode(&exec::Line {
            label: String::new(),
            surface: surface.into(),
            text: text.into(),
        }),
    )?;
    decode(&ops::bytes(ctx, decode(&out)?)?)
}

/// The cell `rd` read at an offset to the empty read that ends it, and
/// closed, which is how a shell reads one.
///
/// # Panics
/// When the cell refuses a read, or holds bytes that are no text.
pub fn drain(client: &mut Client, rd: Rd) -> String {
    let h = client.open(rd, Rights::READ).unwrap();
    let mut bytes = Vec::new();
    loop {
        let at = bytes.len() as u64;
        let chunk = client.read(h, at, 64).unwrap();
        if chunk.is_empty() {
            break;
        }
        bytes.extend(chunk);
    }
    client.close(h).unwrap();
    String::from_utf8(bytes).unwrap()
}

/// The cell read at `at`, as a shell reads a following one.
///
/// # Errors
/// The fault the read was sent back with.
///
/// # Panics
/// When the bytes read are no text.
pub fn next(client: &mut Client, h: Handle, at: u64) -> Result<String, Fault> {
    Ok(String::from_utf8(client.read(h, at, 64)?).unwrap())
}

/// Everything the cell holds from `at` on, read as a shell reads a
/// following one, to the `Busy` that says it has nothing more yet.
///
/// # Panics
/// When a read is refused for anything else, or answers nothing.
pub fn so_far(client: &mut Client, h: Handle, at: u64) -> String {
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        let read = client.read(h, at + bytes.len() as u64, 64);
        let Ok(chunk) = read else {
            assert_eq!(read, Err(Fault::Kernel(Error::Busy)));
            return String::from_utf8(bytes).unwrap();
        };
        assert!(!chunk.is_empty(), "a follower is never over");
        bytes.extend(chunk);
    }
}

/// The handles `/sys/core` says are watching `rd`.
///
/// # Panics
/// When `/sys/core` cannot be read.
pub fn watchers(client: &mut Client, rd: Rd) -> Vec<String> {
    let core = client.resolve("/sys/core").unwrap();
    let text = String::from_utf8(client.read_all(core).unwrap()).unwrap();
    let held = format!(" rd={} ", rd.0);
    text.lines()
        .filter(|line| line.starts_with("handle ") && line.contains(&held))
        .filter(|line| line.ends_with("watch=on"))
        .map(str::to_string)
        .collect()
}
