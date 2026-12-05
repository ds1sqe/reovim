//! A bracket token stack; syntax supplies tokens and the enclosing seed.

use alloc::vec::Vec;
use reovim_client_api::looks::Look;
use reovim_kernel_interface::Error;
use reovim_sdk::sgr;

pub const BRACKETS: usize = 512;
pub const DEPTH: usize = 64;
const RUNS: usize = 4096;
const COLORS: [u64; 6] = [
    sgr::RAINBOW1,
    sgr::RAINBOW2,
    sgr::RAINBOW3,
    sgr::RAINBOW4,
    sgr::RAINBOW5,
    sgr::RAINBOW6,
];

#[derive(Clone, Debug)]
pub struct Opening {
    pub at: u64,
    pub close: u8,
}

pub struct Painted {
    pub items: Vec<Look>,
    pub bounded: bool,
}

pub const fn closing(byte: u8) -> Option<u8> {
    match byte {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        b'<' => Some(b'>'),
        _ => None,
    }
}

pub fn paint(seed: &[Opening], tokens: &[(u64, u8)]) -> Painted {
    let mut stack = seed.to_vec();
    let mut answer = Painted { items: Vec::new(), bounded: false };
    for (count, &(at, byte)) in tokens.iter().enumerate() {
        if count == BRACKETS || answer.items.len() == RUNS {
            answer.bounded = true;
            break;
        }
        let Ok(depth) = step(&mut stack, at, byte) else {
            answer.bounded = true;
            break;
        };
        if let Some(depth) = depth {
            answer.items.push(colored(at, depth));
        }
    }
    answer
}

pub fn step(
    stack: &mut Vec<Opening>,
    at: u64,
    byte: u8,
) -> Result<Option<usize>, Error> {
    if let Some(close) = closing(byte) {
        let depth = stack.len();
        if depth == DEPTH {
            return Err(Error::NoSpace);
        }
        stack.push(Opening { at, close });
        return Ok(Some(depth));
    }
    if stack.last().is_some_and(|opening| opening.close == byte) {
        stack.pop();
        return Ok(Some(stack.len()));
    }
    Ok(None)
}

const fn colored(at: u64, depth: usize) -> Look {
    Look {
        from: at,
        to: at + 1,
        style: COLORS[depth % COLORS.len()],
        priority: 200,
        until: 0,
    }
}

#[cfg(test)]
mod tests;
