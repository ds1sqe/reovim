//! Bounded tty bytes and observed-time Escape decisions.
//!
//! No bytes are an error: what they are is a key, or they are dropped. A
//! link may bring a sequence in pieces, however far apart.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::Error;
use crate::term::{Event, Key, Paste, Pointer};

#[path = "pasting.rs"]
mod pasting;

use pasting::Pasting;

pub(super) const ESC_WAIT: Duration = Duration::from_millis(10);
/// `ESC [` and `ESC O` begin a sequence, and are Alt and a letter too. A
/// slow link has this long to bring the rest.
const REST_WAIT: Duration = Duration::from_secs(3);
/// Shorter for `ESC O`: Alt and `O` is typed to open a line, and the
/// arrows of `ESC O` are not asked for.
const OPEN_WAIT: Duration = Duration::from_millis(500);
/// This long behind an Escape that was given as a key, the rest of a
/// sequence is still known by its form.
const LATE_WAIT: Duration = Duration::from_millis(100);
/// A longer sequence is dropped, up to its last byte.
const SEQUENCE: usize = 64;

pub(super) struct Decoder {
    bytes: [u8; SEQUENCE],
    used: usize,
    started: Option<Instant>,
    explicit_alt: bool,
    /// When the last read was, unless more waited to be read behind it.
    quiet: Option<Instant>,
    /// When the Escape came that was the last key, if it stood alone.
    escaped: Option<Instant>,
    /// The paste under way, whose bytes are text and never keys.
    pasting: Option<Pasting>,
}

#[derive(Clone, Copy)]
enum Token {
    More,
    Skip,
    /// The last byte does not go on with those before it.
    Broken,
    Key(KeyEvent),
    Pointer(Pointer),
    Legacy(KeyEvent),
    Escape,
    Evidence(bool),
    Paste,
}

impl Decoder {
    pub(super) const fn new() -> Self {
        Self {
            bytes: [0; SEQUENCE],
            used: 0,
            started: None,
            explicit_alt: false,
            quiet: None,
            escaped: None,
            pasting: None,
        }
    }

    /// When the bytes so far are keys if no more come. A sequence past
    /// its first two bytes has none: nobody types one, so the rest is
    /// still on its way.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let wait = match self.bytes[..self.used] {
            [27] => ESC_WAIT,
            [27, b'['] => REST_WAIT,
            [27, b'O'] => OPEN_WAIT,
            _ => return None,
        };
        self.quiet.map(|at| at + wait)
    }

    /// More waits to be read: no time runs out before it is.
    pub(super) const fn more(&mut self) {
        self.quiet = None;
    }

    pub(super) fn expire(
        &mut self,
        now: Instant,
        emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
    ) -> Result<(), Error> {
        expire(self, now, emit)
    }

    pub(super) fn feed(
        &mut self,
        bytes: &[u8],
        at: Instant,
        emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.expire(at, emit)?;
        let escaped = self.escaped.take();
        if escaped.is_some_and(|esc| at < esc + LATE_WAIT) && late(bytes) {
            put(self, 27, at);
        }
        self.quiet = Some(at);
        let mut rest = bytes;
        while !rest.is_empty() {
            rest = self.next(rest, at, emit)?;
        }
        Ok(())
    }

    /// Take all `bytes` a paste under way has, or else one; the rest.
    fn next<'a>(
        &mut self,
        bytes: &'a [u8],
        at: Instant,
        emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
    ) -> Result<&'a [u8], Error> {
        let Some(pasting) = &mut self.pasting else {
            let (first, rest) = bytes.split_at(bytes.len().min(1));
            first.iter().try_for_each(|byte| push(self, *byte, at, emit))?;
            return Ok(rest);
        };
        let taken = pasting.take(bytes, at);
        if taken.over {
            self.pasting = None;
        }
        taken.event.map_or(Ok(()), |event| emit(event, at))?;
        Ok(taken.rest)
    }
}

fn expire(
    decoder: &mut Decoder,
    now: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    if decoder.deadline().is_none_or(|deadline| now < deadline) {
        return Ok(());
    }
    if decoder.used == 1 {
        decoder.escaped = decoder.started;
    }
    cut(decoder, now, emit)
}

/// Whether one read begins with a whole sequence but for its Escape: `[`
/// and an arrow, Home or End, or `[` and what has a number in it. No hand
/// types that at once, and no command is spelled so.
///
/// `O` and a letter is not told apart: `OH` opens a line and types too.
fn late(bytes: &[u8]) -> bool {
    let Some(rest) = bytes.strip_prefix(b"[") else { return false };
    let params = rest.iter().take_while(|byte| matches!(byte, b'0'..=b'?'));
    let (params, last) = rest.split_at(params.count());
    match last.first() {
        Some(code) if params.is_empty() => direction(*code).is_some(),
        Some(0x40..=0x7e) => params.iter().any(u8::is_ascii_digit),
        _ => false,
    }
}

/// No more comes of the bytes so far: they are the keys they can be when
/// typed, and half a sequence or half a letter is none.
fn cut(
    decoder: &mut Decoder,
    now: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    let at = decoder.started.take().unwrap_or(now);
    let used = core::mem::take(&mut decoder.used);
    match decoder.bytes[..used] {
        // Behind an Escape typed the half of a letter is dropped alone.
        [27] | [27, 128..=255, ..] => emit(Event::Key(Key::Esc), at),
        [27, byte @ (b'[' | b'O')] => {
            let key = KeyEvent::from(KeyCode::Char(char::from(byte)));
            legacy(key, decoder.explicit_alt, at, emit)
        }
        _ => Ok(()),
    }
}

fn push(
    decoder: &mut Decoder,
    byte: u8,
    at: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    put(decoder, byte, at);
    let mut found = token(&decoder.bytes[..decoder.used]);
    if matches!(found, Token::Broken) {
        decoder.used -= 1;
        cut(decoder, at, emit)?;
        put(decoder, byte, at);
        found = token(&decoder.bytes[..1]);
    }
    deliver(decoder, found, at, emit)
}

/// Keep `byte`; past the most a sequence holds only the last one counts.
fn put(decoder: &mut Decoder, byte: u8, at: Instant) {
    decoder.started.get_or_insert(at);
    decoder.used = (decoder.used + 1).min(SEQUENCE);
    decoder.bytes[decoder.used - 1] = byte;
}

fn deliver(
    decoder: &mut Decoder,
    token: Token,
    now: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    let at = decoder.started.unwrap_or(now);
    match token {
        Token::More => return Ok(()),
        Token::Escape => {
            emit(Event::Key(Key::Esc), at)?;
            decoder.bytes[0] = 27;
            decoder.used = 1;
            decoder.started = Some(now);
            return Ok(());
        }
        Token::Key(event) => {
            decoder.explicit_alt |= event.modifiers.contains(KeyModifiers::ALT);
            native(event, at, emit)?;
        }
        Token::Pointer(event) => emit(Event::Pointer(event), at)?,
        Token::Legacy(event) => {
            legacy(event, decoder.explicit_alt, at, emit)?;
        }
        Token::Evidence(explicit) => decoder.explicit_alt |= explicit,
        Token::Paste => decoder.pasting = Some(Pasting::new(now)),
        Token::Skip | Token::Broken => {}
    }
    decoder.used = 0;
    decoder.started = None;
    Ok(())
}

fn native(
    event: KeyEvent,
    at: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    if let Some(key) = super::super::decode(event) {
        emit(Event::Key(key), at)?;
    }
    if let Some(key) = super::super::PENDING_KEY.with(core::cell::Cell::take) {
        emit(Event::Key(key), at)?;
    }
    Ok(())
}

fn legacy(
    mut event: KeyEvent,
    explicit: bool,
    at: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    if explicit || event.modifiers.contains(KeyModifiers::CONTROL) {
        emit(Event::Key(Key::Esc), at)?;
    } else {
        event.modifiers |= KeyModifiers::ALT;
    }
    native(event, at, emit)
}

fn token(bytes: &[u8]) -> Token {
    if bytes[0] != 27 {
        return plain(bytes);
    }
    let Some(next) = bytes.get(1) else { return Token::More };
    match next {
        27 => Token::Escape,
        b'[' => csi(&bytes[2..]),
        b'O' => ss3(&bytes[2..]),
        _ => legacy_token(&bytes[1..]),
    }
}

fn legacy_token(bytes: &[u8]) -> Token {
    match plain(bytes) {
        Token::Key(event) => Token::Legacy(event),
        Token::Skip => Token::Broken,
        other => other,
    }
}

fn plain(bytes: &[u8]) -> Token {
    let code = match bytes[0] {
        b'\r' => KeyCode::Enter,
        b'\t' => KeyCode::Tab,
        127 => KeyCode::Backspace,
        0 => return control(' '),
        byte @ 1..=26 => return control(char::from(byte - 1 + b'a')),
        byte @ 28..=31 => return control(char::from(byte - 28 + b'4')),
        _ => return utf8(bytes),
    };
    Token::Key(KeyEvent::from(code))
}

const fn control(c: char) -> Token {
    Token::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn utf8(bytes: &[u8]) -> Token {
    match core::str::from_utf8(bytes) {
        Ok(text) => text.chars().next().map_or(Token::Skip, |c| {
            Token::Key(KeyEvent::from(KeyCode::Char(c)))
        }),
        Err(error) if error.error_len().is_none() => Token::More,
        // Of no letter, alone or after the half of one.
        Err(_) if bytes.len() == 1 => Token::Skip,
        Err(_) => Token::Broken,
    }
}

fn ss3(bytes: &[u8]) -> Token {
    let code = match bytes.last() {
        None | Some(0x20..=0x3f) => return Token::More,
        Some(code @ 0x40..=0x7e) => *code,
        Some(_) => return Token::Broken,
    };
    direction(code).map_or(Token::Skip, |key| Token::Key(KeyEvent::from(key)))
}

const fn direction(code: u8) -> Option<KeyCode> {
    match code {
        b'A' => Some(KeyCode::Up),
        b'B' => Some(KeyCode::Down),
        b'C' => Some(KeyCode::Right),
        b'D' => Some(KeyCode::Left),
        b'H' => Some(KeyCode::Home),
        b'F' => Some(KeyCode::End),
        _ => None,
    }
}

fn csi(bytes: &[u8]) -> Token {
    match bytes.last() {
        // The function keys of a Linux console: `ESC [ [ A`.
        Some(b'[') if bytes.len() == 1 => return Token::More,
        None | Some(0x20..=0x3f) => return Token::More,
        Some(0x40..=0x7e) => {}
        Some(_) => return Token::Broken,
    }
    // What a terminal should not have sent is no key.
    let whole = bytes.len() + 2 < SEQUENCE;
    let text = core::str::from_utf8(bytes).ok().filter(|_| whole);
    text.and_then(|text| sequence(text).ok()).unwrap_or(Token::Skip)
}

/// The sequence of parameters and a last byte that `text` is.
fn sequence(text: &str) -> Result<Token, Error> {
    let (params, last) = text.split_at(text.len() - 1);
    let final_byte = last.as_bytes()[0];
    if let Some(flags) = params.strip_prefix('?') {
        return reply(final_byte, flags);
    }
    if let Some(params) = params.strip_prefix('<') {
        return mouse(params, final_byte);
    }
    if params.starts_with(['>', '=', '[']) {
        return Ok(Token::Skip);
    }
    csi_key(final_byte, params)
}

fn reply(final_byte: u8, params: &str) -> Result<Token, Error> {
    if final_byte == b'u' {
        return Ok(Token::Evidence(number(params)? & 1 != 0));
    }
    Ok(Token::Skip)
}

fn mouse(params: &str, final_byte: u8) -> Result<Token, Error> {
    if !matches!(final_byte, b'M' | b'm') {
        return Ok(Token::Skip);
    }
    let mut fields = params.split(';');
    let code = number(fields.next().ok_or(Error::Io)?)?;
    let col = coordinate(fields.next().ok_or(Error::Io)?)?;
    let row = coordinate(fields.next().ok_or(Error::Io)?)?;
    if fields.next().is_some() {
        return Err(Error::Io);
    }
    let Ok(code @ 0..=127) = u8::try_from(code) else {
        return Ok(Token::Skip);
    };
    let modifiers = (code & 4) >> 2 | (code & 16) >> 3 | (code & 8) >> 1;
    let mut point = Pointer {
        row,
        col,
        action: 1,
        button: match code & 3 {
            3 => 0,
            button => button + 1,
        },
        modifiers,
        dy: 0,
        dx: 0,
    };
    if code & 64 != 0 {
        return Ok(wheel(point, code, final_byte));
    }
    point.action =
        if final_byte == b'm' { 2 } else { u8::from(code & 32 == 0) };
    if point.action == 1 && point.button == 0 {
        return Ok(Token::Skip);
    }
    Ok(Token::Pointer(point))
}

fn coordinate(text: &str) -> Result<u16, Error> {
    let zero = number(text)?.checked_sub(1).ok_or(Error::Io)?;
    u16::try_from(zero).map_err(|_| Error::Io)
}

const fn wheel(mut point: Pointer, code: u8, final_byte: u8) -> Token {
    if final_byte != b'M' {
        return Token::Skip;
    }
    let (dx, dy) = match code & 3 {
        0 => (0, -1),
        1 => (0, 1),
        2 => (-1, 0),
        _ => (1, 0),
    };
    point.action = 3;
    point.button = 0;
    point.dx = dx;
    point.dy = dy;
    Token::Pointer(point)
}

fn csi_key(final_byte: u8, params: &str) -> Result<Token, Error> {
    if final_byte == b'u' {
        return unicode_key(params);
    }
    if final_byte == b'~' {
        return tilde(params);
    }
    if let Some(code) = direction(final_byte) {
        return Ok(Token::Key(KeyEvent::from(code)));
    }
    Ok(Token::Skip)
}

fn number(text: &str) -> Result<u32, Error> {
    text.parse().map_err(|_| Error::Io)
}

fn unicode_key(params: &str) -> Result<Token, Error> {
    let mut parts = params.split(';');
    let code = parts.next().ok_or(Error::Io)?;
    let mut codes = code.split(':');
    let mut code = number(codes.next().ok_or(Error::Io)?)?;
    let shifted = codes.next().map(number).transpose()?;
    let mods = parts.next().unwrap_or("1");
    let mut mods = mods.split(':');
    let modifiers = number(mods.next().ok_or(Error::Io)?)?;
    let kind = mods.next().map_or(Ok(1), number)?;
    if modifiers.checked_sub(1).ok_or(Error::Io)? & 1 != 0 {
        code = shifted.unwrap_or(code);
    }
    encoded(code, modifiers, kind)
}

fn tilde(params: &str) -> Result<Token, Error> {
    let mut parts = params.split(';');
    let code = number(parts.next().ok_or(Error::Io)?)?;
    if code == 27 {
        let modifiers = number(parts.next().ok_or(Error::Io)?)?;
        let code = number(parts.next().ok_or(Error::Io)?)?;
        return encoded(code, modifiers, 1);
    }
    let key = match code {
        1 | 7 => KeyCode::Home,
        3 => KeyCode::Delete,
        4 | 8 => KeyCode::End,
        200 => return Ok(Token::Paste),
        _ => return Ok(Token::Skip),
    };
    Ok(Token::Key(KeyEvent::from(key)))
}

fn encoded(code: u32, modifiers: u32, kind: u32) -> Result<Token, Error> {
    let modifiers = modifiers.checked_sub(1).ok_or(Error::Io)?;
    let _scalar = char::from_u32(code).ok_or(Error::Io)?;
    if kind == 3 {
        return Ok(Token::Evidence(modifiers & 2 != 0));
    }
    if !matches!(kind, 1 | 2) {
        return Err(Error::Io);
    }
    let Some(code) = encoded_code(code) else { return Ok(Token::Skip) };
    let mut flags = KeyModifiers::NONE;
    flags.set(KeyModifiers::SHIFT, modifiers & 1 != 0);
    flags.set(KeyModifiers::ALT, modifiers & 2 != 0);
    flags.set(KeyModifiers::CONTROL, modifiers & 4 != 0);
    let event = KeyEvent::new_with_kind(code, flags, KeyEventKind::Press);
    Ok(Token::Key(event))
}

fn encoded_code(code: u32) -> Option<KeyCode> {
    match code {
        27 => Some(KeyCode::Esc),
        13 => Some(KeyCode::Enter),
        9 => Some(KeyCode::Tab),
        127 => Some(KeyCode::Backspace),
        57350 => Some(KeyCode::Left),
        57351 => Some(KeyCode::Right),
        57352 => Some(KeyCode::Up),
        57353 => Some(KeyCode::Down),
        57356 => Some(KeyCode::Home),
        57357 => Some(KeyCode::End),
        57344..=63743 => None,
        value => char::from_u32(value).map(KeyCode::Char),
    }
}

#[cfg(test)]
#[path = "decoder_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pasting_tests.rs"]
mod pasting_tests;
