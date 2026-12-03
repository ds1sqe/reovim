//! Reference spelling shared by editor entry points and text views.
//!
//! `split("notes.md#intro")` gives the path and its heading locator.

/// Whether a file name selects Markdown, even without a syntax provider.
///
/// ```
/// assert!(reovim_client_api::reference::markdown("plans/a.markdown"));
/// ```
#[must_use]
pub fn markdown(name: &str) -> bool {
    [".md", ".markdown"].iter().any(|end| name.ends_with(end))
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
