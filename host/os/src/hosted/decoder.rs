//! Bounded tty bytes and observed-time Escape decisions.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::Error;
use crate::term::{Event, Key, Pointer};

pub(super) const ESC_WAIT: Duration = Duration::from_millis(10);
const SEQUENCE: usize = 64;

pub(super) struct Decoder {
    bytes: [u8; SEQUENCE],
    used: usize,
    started: Option<Instant>,
    explicit_alt: bool,
}

#[derive(Clone, Copy)]
enum Token {
    More,
    Skip,
    Key(KeyEvent),
    Pointer(Pointer),
    Legacy(KeyEvent),
    Escape,
    Evidence(bool),
}

impl Decoder {
    pub(super) const fn new() -> Self {
        Self {
            bytes: [0; SEQUENCE],
            used: 0,
            started: None,
            explicit_alt: false,
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        (self.used > 0 && self.bytes[0] == 27)
            .then(|| self.started.map(|at| at + ESC_WAIT))
            .flatten()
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
        bytes.iter().try_for_each(|byte| push(self, *byte, at, emit))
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
    if decoder.used != 1 {
        return Err(Error::Io);
    }
    let at = decoder.started.take().ok_or(Error::Io)?;
    decoder.used = 0;
    emit(Event::Key(Key::Esc), at)
}

fn push(
    decoder: &mut Decoder,
    byte: u8,
    at: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    if decoder.used == SEQUENCE {
        return Err(Error::Io);
    }
    decoder.started.get_or_insert(at);
    decoder.bytes[decoder.used] = byte;
    decoder.used += 1;
    let token = token(&decoder.bytes[..decoder.used])?;
    deliver(decoder, token, at, emit)
}

fn deliver(
    decoder: &mut Decoder,
    token: Token,
    now: Instant,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<(), Error> {
    let at = decoder.started.ok_or(Error::Io)?;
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
        Token::Skip => {}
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

fn token(bytes: &[u8]) -> Result<Token, Error> {
    if bytes[0] != 27 {
        return plain(bytes);
    }
    let Some(next) = bytes.get(1) else { return Ok(Token::More) };
    match next {
        27 => Ok(Token::Escape),
        b'[' => csi(&bytes[2..]),
        b'O' => Ok(ss3(&bytes[2..])),
        _ => legacy_token(&bytes[1..]),
    }
}

fn legacy_token(bytes: &[u8]) -> Result<Token, Error> {
    match plain(bytes)? {
        Token::Key(event) => Ok(Token::Legacy(event)),
        other => Ok(other),
    }
}

fn plain(bytes: &[u8]) -> Result<Token, Error> {
    let code = match bytes[0] {
        b'\r' => KeyCode::Enter,
        b'\t' => KeyCode::Tab,
        127 => KeyCode::Backspace,
        0 => return Ok(control(' ')),
        byte @ 1..=26 => return Ok(control(char::from(byte - 1 + b'a'))),
        byte @ 28..=31 => return Ok(control(char::from(byte - 28 + b'4'))),
        _ => return utf8(bytes),
    };
    Ok(Token::Key(KeyEvent::from(code)))
}

const fn control(c: char) -> Token {
    Token::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn utf8(bytes: &[u8]) -> Result<Token, Error> {
    match core::str::from_utf8(bytes) {
        Ok(text) => Ok(Token::Key(KeyEvent::from(KeyCode::Char(
            text.chars().next().ok_or(Error::Io)?,
        )))),
        Err(error) if error.error_len().is_none() && bytes.len() < 4 => {
            Ok(Token::More)
        }
        Err(_) => Err(Error::Io),
    }
}

fn ss3(bytes: &[u8]) -> Token {
    let Some(code) = bytes.first() else { return Token::More };
    direction(*code).map_or(Token::Skip, |key| Token::Key(KeyEvent::from(key)))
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

fn csi(bytes: &[u8]) -> Result<Token, Error> {
    let Some(final_byte) = bytes.last() else { return Ok(Token::More) };
    if !(0x40..=0x7e).contains(final_byte) {
        return Ok(Token::More);
    }
    let params = core::str::from_utf8(&bytes[..bytes.len() - 1])
        .map_err(|_| Error::Io)?;
    if let Some(flags) = params.strip_prefix('?') {
        return reply(*final_byte, flags);
    }
    if let Some(params) = params.strip_prefix('<') {
        return mouse(params, *final_byte);
    }
    if params.starts_with(['>', '=']) {
        return Ok(Token::Skip);
    }
    csi_key(*final_byte, params)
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
        4 | 8 => KeyCode::End,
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
