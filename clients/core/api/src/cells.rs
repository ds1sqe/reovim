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
