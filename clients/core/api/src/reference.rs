//! Reference spelling shared by editor entry points and text views.
//!
//! `split("notes.md#intro")` gives the path and its heading locator.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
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

/// One end of a [`Place`]: a line and a column in bytes, both from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub line: usize,
    pub column: Option<usize>,
}

/// Where in a text a reference points: one point, or the span up to and
/// including `last`, whole lines when neither end has a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub first: Point,
    pub last: Option<Point>,
}

/// The place `text` begins with, and its spelling without what follows.
///
/// The forms are those of the GNU error messages, `LINE`, `LINE:COL`,
/// `LINE-LINE`, `LINE.COL-COL` and `LINE.COL-LINE.COL`, and
/// `LINE:COL-LINE:COL` beside them. A message, a closing quote or bracket
/// and the end of a sentence may follow; anything else is no place.
///
/// ```
/// use reovim_client_api::reference::place;
/// assert_eq!(place("12:9: error: x").unwrap().1, "12:9");
/// assert_eq!(place("12.9-14.").unwrap().1, "12.9-14");
/// assert_eq!(place("12-zz"), None);
/// ```
#[must_use]
pub fn place(text: &str) -> Option<(Place, &str)> {
    let (numbers, marks) = numbers(text);
    (1..=numbers.len()).rev().find_map(|count| {
        let end = numbers[count - 1].1;
        let place = shaped(&marks[..count - 1], &numbers)?;
        ends(&text[end..]).then(|| (place, &text[..end]))
    })
}

/// Up to four numbers with where each ends, and the marks between them.
fn numbers(text: &str) -> (Vec<(usize, usize)>, String) {
    let (mut numbers, mut marks) = (Vec::new(), String::new());
    let mut start = 0;
    while numbers.len() < 4 {
        let rest = &text[start..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let end = start + digits;
        let Ok(number) = text[start..end].parse() else { break };
        numbers.push((number, end));
        let Some(mark @ (':' | '.' | '-')) = text[end..].chars().next() else {
            break;
        };
        marks.push(mark);
        start = end + 1;
    }
    (numbers, marks)
}

fn shaped(marks: &str, numbers: &[(usize, usize)]) -> Option<Place> {
    let point = |line: usize, column: Option<usize>| Point {
        line: numbers[line].0,
        column: column.map(|at| numbers[at].0),
    };
    let (first, last) = match marks {
        // Two of these name no span, and open at their first end.
        "" | "-:" => (point(0, None), None),
        ":" | ":-" => (point(0, Some(1)), None),
        "-" => (point(0, None), Some(point(1, None))),
        ".-" => (point(0, Some(1)), Some(point(0, Some(2)))),
        ".-." | ":-:" => (point(0, Some(1)), Some(point(2, Some(3)))),
        _ => return None,
    };
    Some(Place { first, last })
}

/// Whether a place may stop before `rest`.
fn ends(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some(':') => !chars.as_str().starts_with(|c: char| c.is_ascii_digit()),
        Some('.' | ',' | ';') => ends(chars.as_str()),
        Some(c) => c.is_whitespace() || "`'\")]>}*".contains(c),
    }
}

/// Split a reference after lookup of its whole spelling has missed.
/// A heading retains its leading hash so a text view can resolve it, and
/// what follows a [`Place`] is dropped.
///
/// ```
/// use reovim_client_api::reference::split;
/// assert_eq!(split("notes.md#intro"), ("notes.md", Some("#intro")));
/// assert_eq!(split("notes:2-4"), ("notes", Some("2-4")));
/// assert_eq!(split("a:b.rs:2: x/y"), ("a:b.rs", Some("2")));
/// ```
#[must_use]
pub fn split(name: &str) -> (&str, Option<&str>) {
    if let Some((path, anchor)) = name.rsplit_once('#')
        && markdown(path)
        && !anchor.is_empty()
    {
        return (path, Some(&name[path.len()..]));
    }
    let placed = name.match_indices(':').find_map(|(at, _)| {
        let (_, locator) = place(&name[at + 1..])?;
        (at > 0).then(|| (&name[..at], Some(locator)))
    });
    placed.unwrap_or_else(|| reovim_sdk::path::split(name))
}

/// `name` without the quotes, brackets or arrow in front of it.
fn unwrapped(name: &str) -> &str {
    let bare = name.trim_start();
    let bare = bare.strip_prefix("-->").unwrap_or(bare);
    bare.trim_start_matches(|c: char| " `'\"([<{*".contains(c))
}

/// The host in front of a reference, and the reference on that host.
///
/// `scp` spells it so: what follows the first colon starts with `/` or
/// `~/`. A file here may have such a name, so look that up first.
///
/// ```
/// use reovim_client_api::reference::hosted;
/// assert_eq!(hosted("x1c:~/a.md:12"), Some(("x1c", "~/a.md:12")));
/// assert_eq!(hosted("a.md:12"), None);
/// assert_eq!(hosted("https://x1c/a"), None);
/// ```
#[must_use]
pub fn hosted(name: &str) -> Option<(&str, &str)> {
    let (host, path) = unwrapped(name).split_once(':')?;
    let named = !host.is_empty()
        && !host.contains(|c: char| c == '/' || c.is_whitespace());
    let rooted = path.starts_with("~/")
        || (path.starts_with('/') && !path.starts_with("//"));
    (named && rooted).then_some((host, path))
}

/// What `open` finds for the reference `name`, and the locator in it.
///
/// A file whose own name is `name` wins, then the path [`split`] reads,
/// then what stands before the first colon, whose view says that it cannot
/// read the rest. Last come the two without the quotes, brackets or arrow
/// around them. `open` answers `None` for a name nothing holds.
///
/// ```
/// use reovim_client_api::reference::find;
/// let open = |name| Ok::<_, ()>((name == "a.rs").then_some(name));
/// assert_eq!(find("(a.rs:3)", open), Ok(Some(("a.rs", "3"))));
/// ```
///
/// # Errors
/// The first error of `open`.
pub fn find<'a, T, E>(
    name: &'a str,
    mut open: impl FnMut(&'a str) -> Result<Option<T>, E>,
) -> Result<Option<(T, &'a str)>, E> {
    if let Some(found) = open(name)? {
        return Ok(Some((found, "")));
    }
    let paths = [name, unwrapped(name)]
        .into_iter()
        .flat_map(|name| [split(name), reovim_sdk::path::split(name)]);
    for (path, locator) in paths {
        if let Some(locator) = locator
            && let Some(found) = open(path)?
        {
            return Ok(Some((found, locator)));
        }
    }
    Ok(None)
}
