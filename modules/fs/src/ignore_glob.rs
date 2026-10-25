//! Bounded byte globs for filesystem ignore rules.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use reovim_kernel_interface::Error;

type Mask = [u64; 4];

pub struct Glob(Box<[Token]>);

enum Token {
    Literal(u8),
    Any,
    Star(bool),
    Directories,
    Class(Mask),
}

impl Glob {
    pub fn parse(pattern: &[u8]) -> Option<Self> {
        let mut tokens = Vec::new();
        let mut at = 0;
        while at < pattern.len() {
            let (token, used) = token(pattern, at)?;
            tokens.push(token);
            at += used;
        }
        Some(Self(tokens.into_boxed_slice()))
    }

    pub fn matches(
        &self,
        path: &[u8],
        work: &mut usize,
    ) -> Result<bool, Error> {
        let mut next = vec![false; path.len() + 1];
        let mut current = next.clone();
        next[path.len()] = true;
        for token in self.0.iter().rev() {
            *work = work.checked_sub(next.len()).ok_or(Error::NoSpace)?;
            current.fill(false);
            advance(token, path, &next, &mut current);
            core::mem::swap(&mut next, &mut current);
        }
        Ok(next[0])
    }
}

fn token(pattern: &[u8], at: usize) -> Option<(Token, usize)> {
    match pattern[at] {
        b'?' => Some((Token::Any, 1)),
        b'*' => Some(stars(pattern, at)),
        b'[' => {
            class(&pattern[at..]).map(|(mask, used)| (Token::Class(mask), used))
        }
        b'\\' => pattern.get(at + 1).map(|&byte| (Token::Literal(byte), 2)),
        byte => Some((Token::Literal(byte), 1)),
    }
}

fn stars(pattern: &[u8], at: usize) -> (Token, usize) {
    let count = pattern[at..].iter().take_while(|&&b| b == b'*').count();
    let end = at + count;
    let boundary = at == 0 || pattern[at - 1] == b'/';
    let slash = pattern.get(end) == Some(&b'/');
    let escaped_slash = pattern[end..].starts_with(b"\\/");
    let recursive = count >= 2
        && boundary
        && (end == pattern.len() || slash || escaped_slash);
    if recursive && slash {
        return (Token::Directories, count + 1);
    }
    (Token::Star(recursive), count)
}

fn advance(token: &Token, path: &[u8], next: &[bool], out: &mut [bool]) {
    if matches!(token, Token::Directories) {
        directories(path, next, out);
        return;
    }
    if let Token::Star(slash) = token {
        out[path.len()] = next[path.len()];
        for at in (0..path.len()).rev() {
            out[at] = next[at] || ((*slash || path[at] != b'/') && out[at + 1]);
        }
        return;
    }
    for at in 0..path.len() {
        out[at] = next[at + 1] && accepts(token, path[at]);
    }
}

fn directories(path: &[u8], next: &[bool], out: &mut [bool]) {
    let mut later = false;
    out[path.len()] = next[path.len()];
    for at in (0..path.len()).rev() {
        later |= path[at] == b'/' && next[at + 1];
        out[at] = next[at] || later;
    }
}

fn accepts(token: &Token, byte: u8) -> bool {
    match token {
        Token::Literal(wanted) => *wanted == byte,
        Token::Any => byte != b'/',
        Token::Class(mask) => byte != b'/' && contains(mask, byte),
        Token::Star(_) | Token::Directories => false,
    }
}

fn class(pattern: &[u8]) -> Option<(Mask, usize)> {
    let negated = matches!(pattern.get(1), Some(b'!' | b'^'));
    let mut at = 1 + usize::from(negated);
    let mut mask = [0; 4];
    let mut first = true;
    while at < pattern.len() {
        if pattern[at] == b']' && !first {
            return Some((negate(mask, negated), at + 1));
        }
        at += member(&pattern[at..], &mut mask)?;
        first = false;
    }
    None
}

fn member(pattern: &[u8], mask: &mut Mask) -> Option<usize> {
    if pattern.starts_with(b"[:") {
        let end = pattern[2..].windows(2).position(|p| p == b":]")? + 2;
        let class = named_class(&pattern[2..end])?;
        for (out, bits) in mask.iter_mut().zip(class) {
            *out |= bits;
        }
        return Some(end + 2);
    }
    let (start, used) = literal(pattern)?;
    insert(mask, start);
    let rest = &pattern[used..];
    if rest.len() >= 2 && rest[0] == b'-' && rest[1] != b']' {
        let (end, tail) = literal(&rest[1..])?;
        for byte in start..=end {
            insert(mask, byte);
        }
        return Some(used + 1 + tail);
    }
    Some(used)
}

fn literal(pattern: &[u8]) -> Option<(u8, usize)> {
    let &first = pattern.first()?;
    if first == b'\\' {
        pattern.get(1).map(|&byte| (byte, 2))
    } else {
        Some((first, 1))
    }
}

fn named_class(name: &[u8]) -> Option<Mask> {
    let mut mask = [0; 4];
    for byte in 0..=u8::MAX {
        if named_member(name, byte)? {
            insert(&mut mask, byte);
        }
    }
    Some(mask)
}

const fn named_member(name: &[u8], byte: u8) -> Option<bool> {
    Some(match name {
        b"alnum" => byte.is_ascii_alphanumeric(),
        b"alpha" => byte.is_ascii_alphabetic(),
        b"blank" => matches!(byte, b' ' | b'\t'),
        b"cntrl" => byte.is_ascii_control(),
        b"digit" => byte.is_ascii_digit(),
        b"graph" => byte.is_ascii_graphic(),
        b"lower" => byte.is_ascii_lowercase(),
        b"print" => byte.is_ascii_graphic() || byte == b' ',
        b"punct" => byte.is_ascii_punctuation(),
        b"space" => byte.is_ascii_whitespace(),
        b"upper" => byte.is_ascii_uppercase(),
        b"xdigit" => byte.is_ascii_hexdigit(),
        _ => return None,
    })
}

fn insert(mask: &mut Mask, byte: u8) {
    mask[usize::from(byte / 64)] |= 1 << (byte % 64);
}

fn contains(mask: &Mask, byte: u8) -> bool {
    mask[usize::from(byte / 64)] & (1 << (byte % 64)) != 0
}

fn negate(mask: Mask, negated: bool) -> Mask {
    if negated { mask.map(|bits| !bits) } else { mask }
}
