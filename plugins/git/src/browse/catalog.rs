//! Immutable pages retain raw references and commit identities behind ids.

use super::{Browse, Choice, Phase, Target, picker_call, ready};
use crate::{blame, preview};
use alloc::{format, string::String, vec::Vec};
use reovim_client_api::chrome::picker;
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Rights};

impl Browse {
    pub(super) fn menu_step(&mut self, ctx: &dyn Calls) -> Result<bool, Error> {
        if let Some(choice) = self.choice.take() {
            return self.selected(ctx, choice);
        }
        let Phase::Menu { first, targets, done } = &mut self.phase else {
            return Err(Error::Invalid);
        };
        if *done {
            return Ok(true);
        }
        let handle = self.query.ok_or(Error::Invalid)?;
        if !ready(ctx, handle)? {
            return Ok(true);
        }
        let (total, items) = if self.branches {
            branches(ctx, handle, *first, targets)?
        } else {
            commits(ctx, handle, *first, targets)?
        };
        *first += items.len() as u64;
        if *first > total || (items.is_empty() && *first < total) {
            return Err(Error::Invalid);
        }
        *done = *first == total;
        picker_call(ctx, |call| {
            call.append(picker::Batch {
                owner: self.owner,
                epoch: self.epoch,
                items,
                done: *done,
                status: String::new(),
            })
        })?;
        Ok(true)
    }

    fn selected(
        &mut self,
        ctx: &dyn Calls,
        choice: Choice,
    ) -> Result<bool, Error> {
        let Choice::Select(id) = choice else { return Ok(false) };
        let Phase::Menu { targets, .. } = &self.phase else {
            return Err(Error::Invalid);
        };
        let at = usize::try_from(id).map_err(|_| Error::Invalid)?;
        let target = targets.get(at).ok_or(Error::Stale)?;
        let (rd, phase) = match target {
            Target::Branch(reference) => (
                repository::Call(&mut &*ctx, self.repo)
                    .checkout(reference.clone())?,
                Phase::Checkout,
            ),
            Target::Commit(commit) => (
                repository::Call(&mut &*ctx, self.repo).show(commit.clone())?,
                Phase::Show { commit: commit.clone(), bytes: Vec::new() },
            ),
        };
        let handle = ctx.open(rd, Rights::READ)?;
        self.close_query(ctx);
        self.query = Some(handle);
        self.phase = phase;
        Ok(true)
    }
}

fn branches(
    ctx: &dyn Calls,
    handle: reovim_kernel_interface::Handle,
    first: u64,
    targets: &mut Vec<Target>,
) -> Result<(u64, Vec<picker::Item>), Error> {
    let page = result::Call(&mut &*ctx, handle)
        .branches(result::Page { first, count: 32 })?;
    let mut items = Vec::new();
    for branch in page.items {
        let id = targets.len() as u64;
        let name = branch
            .reference
            .strip_prefix(b"refs/")
            .unwrap_or(&branch.reference);
        items.push(picker::Item {
            id,
            text: clipped(
                &format!(
                    "{} {}",
                    if branch.current { "*" } else { " " },
                    preview::display(name, 4096)?,
                ),
                1024,
            ),
            doc: clipped(
                &format!(
                    "{}{}",
                    preview::display(&branch.reference, 4096)?,
                    if branch.remote { " (detach at remote tip)" } else { "" },
                ),
                4096,
            ),
        });
        targets.push(Target::Branch(branch.reference));
    }
    Ok((page.total, items))
}

fn commits(
    ctx: &dyn Calls,
    handle: reovim_kernel_interface::Handle,
    first: u64,
    targets: &mut Vec<Target>,
) -> Result<(u64, Vec<picker::Item>), Error> {
    let page = result::Call(&mut &*ctx, handle)
        .log(result::Page { first, count: 32 })?;
    let mut items = Vec::new();
    for commit in page.items {
        items.push(picker::Item {
            id: targets.len() as u64,
            text: clipped(
                &format!(
                    "{} {}",
                    blame::hash(&commit.id),
                    preview::display(&commit.summary, 16384)?,
                ),
                1024,
            ),
            doc: clipped(
                &format!(
                    "{} · Unix {} · {}",
                    preview::display(&commit.author, 4096)?,
                    commit.time,
                    full_hash(&commit.id),
                ),
                4096,
            ),
        });
        targets.push(Target::Commit(commit.id));
    }
    Ok((page.total, items))
}

fn full_hash(id: &result::Oid) -> String {
    use core::fmt::Write as _;
    let mut text = String::new();
    for byte in &id.bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn clipped(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.into();
    }
    let mut end = limit - " [truncated]".len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} [truncated]", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_truncate_visibly_at_a_unicode_boundary() {
        let text = "é".repeat(1024);
        let label = clipped(&text, 1024);
        assert!(label.ends_with(" [truncated]"));
        assert!(text.starts_with(label.trim_end_matches(" [truncated]")));
        assert!(label.len() <= 1024);
    }
}
