//! How a control character is shown where it must not be sent.

use alloc::borrow::Cow;

/// The chars that show `c`: a control character by the form Neovim gives
/// it, any other char by itself.
///
/// What a text, a name or a message holds goes to a terminal through this,
/// so that it cannot give the terminal an order. A tab that stands for
/// blanks is the caller's.
///
/// ```
/// use reovim_sdk::shown::visible;
/// let shown = |c| visible(c).collect::<String>();
/// assert_eq!(shown('\u{1b}'), "^[");
/// assert_eq!(shown('\u{7f}'), "^?");
/// assert_eq!(shown('\u{9b}'), "<9b>");
/// assert_eq!(shown('é'), "é");
/// ```
pub fn visible(c: char) -> impl Iterator<Item = char> {
    let digit = |of: u32| char::from_digit(of & 15, 16).unwrap_or('0');
    let code = c as u32;
    let (form, count) = match c {
        // Bit 6 turned: `^@` for 0 to `^_` for 31, and `^?` for 127.
        '\0'..='\u{1f}' | '\u{7f}' => {
            (['^', char::from_u32(code ^ 64).unwrap_or('?'), ' ', ' '], 2)
        }
        '\u{80}'..='\u{9f}' => (['<', digit(code >> 4), digit(code), '>'], 4),
        c => ([c, ' ', ' ', ' '], 1),
    };
    form.into_iter().take(count)
}

/// `text` on one line, each control character as [`visible`] shows it, a
/// tab and a line end too.
///
/// ```
/// use reovim_sdk::shown::one_line;
/// assert_eq!(one_line("a\tb\nc"), "a^Ib^Jc");
/// assert_eq!(one_line("plain"), "plain");
/// ```
#[must_use]
pub fn one_line(text: &str) -> Cow<'_, str> {
    if text.contains(char::is_control) {
        return text.chars().flat_map(visible).collect();
    }
    Cow::Borrowed(text)
}
