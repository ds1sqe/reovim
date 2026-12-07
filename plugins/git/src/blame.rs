//! Attribution is fenced by the captured draft generation and Buffer head.

use crate::{Git, Served, preview, schedule};
use alloc::{format, string::String};
use reovim_client_api::git;
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

pub struct Blame {
    pub handle: Handle,
    generation: u64,
    revision: u64,
    line: u64,
}

impl Git {
    pub(super) fn start_blame(
        &self,
        ctx: &dyn Calls,
        at: usize,
        request: &git::Selected,
    ) -> Result<(), Error> {
        let mut served = self.served.borrow_mut();
        let served = &mut served[at];
        if served.blame.is_some() {
            return Err(Error::Busy);
        }
        if request.revision == 0
            || schedule::head(ctx, served.draft)? != request.revision
            || schedule::buffer_head(ctx, served.buffer)? != request.revision
        {
            return Err(Error::Stale);
        }
        let generation = schedule::generation(ctx, served.draft)?;
        let rd = repository::Call(&mut &*ctx, served.repo.1).blame(
            repository::File {
                path: served.path.clone(),
                buffer: served.buffer,
                expected: request.revision,
            },
        )?;
        served.blame = Some(Blame {
            handle: ctx.open(rd, Rights::READ)?,
            generation,
            revision: request.revision,
            line: request.line,
        });
        Ok(())
    }

    pub(super) fn blame_step(&self, ctx: &dyn Calls, served: &mut Served) {
        let Some(blame) = served.blame.take() else { return };
        match attribution(ctx, served, &blame) {
            Ok(None) => {
                served.blame = Some(blame);
                return;
            }
            Ok(Some(message)) => {
                let _ = self.messages.push(ctx, 6, &message);
            }
            Err(Error::Stale) => {}
            Err(error) => {
                let path = String::from_utf8_lossy(&served.path);
                let message = format!("Git blame {path}: {error:?}");
                let _ = self.messages.push(ctx, 4, &message);
            }
        }
        let _ = ops::close(ctx, blame.handle);
    }
}

fn attribution(
    ctx: &dyn Calls,
    served: &Served,
    blame: &Blame,
) -> Result<Option<String>, Error> {
    let state = result::Call(&mut &*ctx, blame.handle).state()?;
    if !state.ready {
        return Ok(None);
    }
    if schedule::generation(ctx, served.draft)? != blame.generation
        || schedule::buffer_head(ctx, served.buffer)? != blame.revision
    {
        return Err(Error::Stale);
    }
    if !state.error.is_empty() {
        return Ok(Some(format!("Git blame: {}", state.error)));
    }
    let page = result::Call(&mut &*ctx, blame.handle)
        .blame(result::Page { first: blame.line, count: 1 })?;
    let line = page.items.first().ok_or(Error::Invalid)?;
    let message = if line.commit.bytes.is_empty() {
        String::from("Not committed yet")
    } else {
        format!(
            "{} · {} · {} · {}",
            preview::display(&line.author, 4096)?,
            age(now(ctx)?, line.time),
            preview::display(&line.summary, 16384)?,
            hash(&line.commit),
        )
    };
    Ok(Some(format!(
        "{}:{}: {message}",
        preview::display(&served.path, 16384)?,
        blame.line + 1,
    )))
}

fn now(ctx: &dyn Calls) -> Result<i64, Error> {
    let rd = cell::resolve(ctx, ROOT, "/sys/info/time")?;
    let bytes = ops::bytes(ctx, rd)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
    let nanos: u64 = text.trim().parse().map_err(|_| Error::Invalid)?;
    i64::try_from(nanos / 1_000_000_000).map_err(|_| Error::Invalid)
}

pub fn hash(id: &result::Oid) -> String {
    use core::fmt::Write as _;
    let mut text = String::new();
    for byte in id.bytes.iter().take(4) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn age(now: i64, time: i64) -> String {
    let elapsed = now.saturating_sub(time);
    let seconds = elapsed.unsigned_abs();
    let (value, unit) = match seconds {
        0..60 => (seconds, "second"),
        60..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        86400..2_592_000 => (seconds / 86400, "day"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    let plural = if value == 1 { "" } else { "s" };
    let when = if elapsed < 0 { "from now" } else { "ago" };
    format!("{value} {unit}{plural} {when}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_author_dates_include_future_and_boundaries() {
        assert_eq!(age(60, 0), "1 minute ago");
        assert_eq!(age(0, 120), "2 minutes from now");
        assert_eq!(age(86400, 0), "1 day ago");
        assert_eq!(age(0, 0), "0 seconds ago");
    }
}
