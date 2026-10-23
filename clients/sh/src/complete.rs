//! Tab: the names a line may begin with, the flags the Driver it names
//! takes, and the names under the cwd. Candidates come from the tree; a
//! path that resolves nowhere offers nothing and is not a fault.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::Calls;
use reovim_sdk::ops;

use crate::{Shell, declared};

/// What may replace the token starting at byte `from` of the line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Completion {
    pub from: usize,
    pub candidates: Vec<String>,
}

/// Candidates for the last token of `line`, which may be empty, from
/// where `shell` stands.
pub fn complete(ctx: &dyn Calls, shell: &Shell, line: &str) -> Completion {
    let mut shell = shell.clone();
    if shell.refresh(ctx).is_err() {
        return Completion::default();
    }
    let shell = &shell;
    let from = line.rfind(' ').map_or(0, |at| at + 1);
    let token = &line[from..];
    let first = line[..from].split_whitespace().count() == 0;
    let candidates = if first {
        names(ctx, shell, token)
    } else if let Some(letters) = token.strip_prefix('-') {
        dashes(ctx, shell, line, letters)
    } else {
        ops::paths(ctx, shell.cwd, token)
    };
    Completion { from, candidates }
}

/// What a line may begin with: the names under PATH, then the builtins.
fn names(ctx: &dyn Calls, shell: &Shell, prefix: &str) -> Vec<String> {
    declared(ctx, shell)
        .unwrap_or_default()
        .into_iter()
        .map(|command| command.name)
        .filter(|name| name.starts_with(prefix))
        .collect()
}

/// The flag fields of the Driver the line names; a name PATH does not
/// hold offers nothing.
fn dashes(
    ctx: &dyn Calls,
    shell: &Shell,
    line: &str,
    letters: &str,
) -> Vec<String> {
    let Some(name) = line.split_whitespace().next() else {
        return Vec::new();
    };
    declared(ctx, shell)
        .unwrap_or_default()
        .iter()
        .find(|command| command.name == name)
        .map(|command| {
            command
                .flags
                .iter()
                .filter(|flag| flag[1..].starts_with(letters))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}
