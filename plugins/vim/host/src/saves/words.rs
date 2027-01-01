//! The words of a `:w` that are no name of a file.

use alloc::{format, string::String};

/// The name that `typed` gives a file to write. Neovim reads `>>`, `!`,
/// `$`, `%` and `#` there as something else, and nothing here expands
/// them, so only a backslash in front makes one a part of the name.
///
/// # Errors
/// What to say of a word that is no name.
pub fn file_name(typed: &str) -> Result<String, String> {
    let begins = |text: &str| text.starts_with(['!', '>', '$']);
    let escaped = typed.strip_prefix('\\').filter(|rest| begins(rest));
    if escaped.is_none() {
        begins_name(typed)?;
    }
    let mut name = String::new();
    let mut chars = escaped.unwrap_or(typed).chars().peekable();
    while let Some(ch) = chars.next() {
        let special = |next: &char| matches!(next, '%' | '#' | '$');
        match ch {
            '\\' => name.push(chars.next_if(special).unwrap_or(ch)),
            '%' | '#' => return Err(expands(ch)),
            _ => name.push(ch),
        }
    }
    Ok(name)
}

fn begins_name(typed: &str) -> Result<(), String> {
    let refusal = match typed.chars().next() {
        Some('!') => {
            "E319: :w cannot send text to a command. \
             Write \\! for a file of that name"
        }
        Some('>') if typed.starts_with(">>") => {
            "E494: Only :w and :up append. Write \\>> for a file of that name"
        }
        Some('>') => "E494: Use w or w>>",
        Some('$') => return Err(expands('$')),
        _ => return Ok(()),
    };
    Err(refusal.into())
}

fn expands(ch: char) -> String {
    format!(
        "E79: Cannot expand {ch} in a file name. \
         Write \\{ch} for the character itself"
    )
}

/// `name` as [`file_name`] reads it back.
pub fn escaped(name: &str) -> String {
    let mut typed = String::new();
    let mut before = None;
    for ch in name.chars() {
        let special = match ch {
            '%' | '#' => true,
            '$' => matches!(before, None | Some('\\')),
            '!' | '>' => before.is_none(),
            _ => false,
        };
        if special {
            typed.push('\\');
        }
        typed.push(ch);
        before = Some(ch);
    }
    typed
}
