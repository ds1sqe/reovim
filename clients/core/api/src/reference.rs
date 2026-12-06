//! Reference spelling shared by editor entry points and text views.
//!
//! `split("notes.md#intro")` gives the path and its heading locator.

use alloc::format;
use alloc::string::String;
use core::fmt::Display;

/// Write a path and locator with the edited filesystem's home abbreviated.
///
/// ```
/// use reovim_client_api::reference::format;
/// assert_eq!(format("/home/me/a", Some("/home/me"), 3), "~/a:3");
/// ```
#[must_use]
pub fn format(name: &str, home: Option<&str>, locator: impl Display) -> String {
    format!("{}:{locator}", path(name, home))
}

/// A filesystem path with its user's home abbreviated.
///
/// ```
/// assert_eq!(reovim_client_api::reference::path("/home/me/a",
///     Some("/home/me")), "~/a");
/// ```
#[must_use]
pub fn path(name: &str, home: Option<&str>) -> String {
    let tail =
        home.and_then(|home| name.strip_prefix(home.trim_end_matches('/')));
    match tail {
        Some("") => "~".into(),
        Some(tail) if tail.starts_with('/') => format!("~{tail}"),
        _ => name.into(),
    }
}

/// Whether a file name selects Markdown, even without a syntax provider.
///
/// ```
/// assert!(reovim_client_api::reference::markdown("plans/a.markdown"));
/// ```
#[must_use]
pub fn markdown(name: &str) -> bool {
    crate::filetypes::language(name) == Some("markdown")
}

/// Split a reference after lookup of its whole spelling has missed.
/// A heading retains its leading hash so a text view can resolve it.
///
/// ```
/// use reovim_client_api::reference::split;
/// assert_eq!(split("notes.md#intro"), ("notes.md", Some("#intro")));
/// assert_eq!(split("notes:2-4"), ("notes", Some("2-4")));
/// ```
#[must_use]
pub fn split(name: &str) -> (&str, Option<&str>) {
    if let Some((path, anchor)) = name.rsplit_once('#')
        && markdown(path)
        && !anchor.is_empty()
    {
        return (path, Some(&name[path.len()..]));
    }
    reovim_sdk::path::split(name)
}
