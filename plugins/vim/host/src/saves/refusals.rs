//! The words of a write that is refused or fails.

use alloc::{format, string::String};

use reovim_sdk::store;

use super::{CHANGED, E212, Named, no_file};
use crate::E13;

/// The line for a refused write, from what the write recorded when it
/// started.
pub(super) fn file_error(named: &Named, cause: &str) -> String {
    use reovim_fs_api::{MODE_CHANGED, PART_WRITTEN};
    use reovim_text_api::{SOURCE_CHANGED, SOURCE_READ_ONLY};
    if let Some(dir) = cause.strip_prefix(reovim_fs_api::NO_TEMPORARY) {
        return format!("{E212}: Cannot create a temporary file in {dir}");
    }
    if let Some(line) = pinned_refusal(cause) {
        return line;
    }
    let changed = cause.strip_prefix(MODE_CHANGED);
    if let Some(copy) = changed.or_else(|| cause.strip_prefix(PART_WRITTEN)) {
        let name = named.absolute.as_deref().unwrap_or("File");
        return recovery(name, changed.is_some(), copy);
    }
    if cause == store::NOT_FILE {
        return no_file(named.relative.as_deref().unwrap_or_default());
    }
    if cause == "Unsupported" {
        return format!("{E212}: Streamed save requires atomic replacement");
    }
    if !matches!(cause, SOURCE_CHANGED | SOURCE_READ_ONLY | store::IS_DIRECTORY)
    {
        return format!("{E212}: {cause}");
    }
    let name =
        named.relative.as_ref().map_or(String::new(), |s| format!("\"{s}\" "));
    match cause {
        SOURCE_CHANGED => format!("{name}{CHANGED}"),
        SOURCE_READ_ONLY => {
            format!("E505: {name}is read-only (add ! to override)")
        }
        _ if name.is_empty() => String::from("E502: Is a directory"),
        _ => format!("E502: {name}is a directory"),
    }
}

pub(super) fn pinned_refusal(cause: &str) -> Option<String> {
    use reovim_fs_api::{KEEP_GROUP, KEEP_MODE, KEEP_OWNER, OTHER_NAMES};
    let reason = match cause {
        KEEP_OWNER => String::from("Cannot keep the file's owner"),
        KEEP_GROUP => String::from("Cannot keep the file's group"),
        KEEP_MODE => String::from("Cannot keep the file's mode"),
        _ => {
            let name = cause.strip_prefix(OTHER_NAMES)?;
            format!(
                "{name} has other names and is too large to be written \
                 over in place"
            )
        }
    };
    Some(format!(
        "{E212}: {reason}. Use :w OTHERNAME to save under another name"
    ))
}

fn recovery(name: &str, mode_changed: bool, copy: &str) -> String {
    let issue = if mode_changed {
        format!("the mode of {name} changed")
    } else {
        format!("{name} is part written")
    };
    if copy.is_empty() {
        return format!("{E212}: {issue}");
    }
    format!("{E212}: {issue}; the whole text is in {copy}")
}

/// The name was free when the write began. A link that leads nowhere was
/// there before, so only a file that `made` tells of has come since.
pub(super) fn occupied(named: &Named, force: bool, made: bool) -> String {
    let name = named.relative.as_deref().unwrap_or("The file");
    match (force, made) {
        (false, _) => E13.into(),
        (true, true) => {
            format!("{E212}: {name} was made meanwhile, give the command again")
        }
        (true, false) => format!("{E212}: Gone"),
    }
}
