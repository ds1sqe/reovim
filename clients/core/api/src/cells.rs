use alloc::borrow::Cow;

/// The chars that show `c`: a control character by the form Neovim gives
/// it, any other char by itself.
///
/// What a text, a name or a message holds goes to a terminal through this,
/// so that it cannot give the terminal an order. A tab that stands for
/// blanks is the caller's.
///
/// ```
/// use reovim_client_api::visible;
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
/// use reovim_client_api::one_line;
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

/// The cells `c` takes on the screen.
///
/// Two or four for a control character, which is shown by its [`visible`]
/// form. Two for the East Asian wide and fullwidth chars a terminal draws
/// double (Hangul, the CJK ideographs, kana, the fullwidth forms,
/// emoji), one for the rest. A line end has the one cell a cursor on it
/// needs. A tab is the caller's, as its width depends on where it stands.
///
/// ```
/// use reovim_client_api::width;
/// assert_eq!(width('界'), 2);
/// assert_eq!(width('\u{1b}'), 2);
/// assert_eq!(width('\u{9b}'), 4);
/// ```
#[must_use]
pub const fn width(c: char) -> usize {
    match c {
        ' '..='~' | '\t' | '\n' => return 1,
        // Above the controls, so that other text leaves at once.
        '\u{a0}'.. => {}
        '\u{80}'.. => return 4,
        _ => return 2,
    }
    let wide = matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

/// The subset of combining marks that block operations group with their
/// base today (U+0300 through U+036F). Layout still uses scalar [width].
///
/// ```
/// use reovim_client_api::combining;
/// assert!(combining('\u{301}'));
/// assert!(!combining('é'));
/// ```
#[must_use]
pub const fn combining(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
}
