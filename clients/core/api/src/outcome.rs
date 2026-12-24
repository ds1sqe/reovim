use alloc::string::ToString;
use alloc::vec::Vec;

use reovim_kernel_interface::{Field, Ty};
use reovim_sdk::{Decode, Encode, Reader, Typed};

use crate::resolver::{Command, Fed, Released};

/// An input's intention, applied by the Client's editing engine.
///
/// ```
/// use reovim_client_api::resolver::Outcome;
/// use reovim_sdk::{decode, encode};
/// assert_eq!(decode::<Outcome>(&encode(&Outcome::Left)), Ok(Outcome::Left));
/// ```
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Consume the input without changing the editor. A Ctrl key or
    /// Delete is the engine's then, as no other outcome says what it does.
    Nothing,
    /// Insert a Unicode scalar; the engine validates it before editing.
    Insert(u64),
    /// Open a line using the engine's indentation policy.
    Newline,
    /// Remove the preceding scalar, joining lines at their boundary.
    Backspace,
    /// Move one scalar left, ending the insertion's undo join.
    Left,
    /// Move one scalar right, ending the insertion's undo join.
    Right,
    /// Move one line up, preserving the wanted column.
    Up,
    /// Move one line down, preserving the wanted column.
    Down,
    /// Move to the current line's start.
    Home,
    /// Move to the current line's end.
    End,
    /// Finish the current insertion and enter normal mode.
    Leave,
    /// Requeue keys with this input's origin and original press.
    Release(Released),
    /// Replay macro or repeat keys through the host's queue.
    Replay(Fed),
    /// Run a complete line through the Client's shell.
    Run(Command),
}

impl Typed for Outcome {
    fn ty() -> Ty {
        let fields = [
            ("Nothing", Ty::Unit),
            ("Insert", Ty::U64),
            ("Newline", Ty::Unit),
            ("Backspace", Ty::Unit),
            ("Left", Ty::Unit),
            ("Right", Ty::Unit),
            ("Up", Ty::Unit),
            ("Down", Ty::Unit),
            ("Home", Ty::Unit),
            ("End", Ty::Unit),
            ("Leave", Ty::Unit),
            ("Release", Released::ty()),
            ("Replay", Fed::ty()),
            ("Run", Command::ty()),
        ];
        Ty::Choice(
            "resolver.Outcome".into(),
            fields
                .into_iter()
                .map(|(name, ty)| Field { name: name.to_string(), ty })
                .collect(),
        )
    }
}

impl Encode for Outcome {
    fn encode(&self, out: &mut Vec<u8>) {
        let tag = match self {
            Self::Nothing => 0,
            Self::Insert(_) => 1,
            Self::Newline => 2,
            Self::Backspace => 3,
            Self::Left => 4,
            Self::Right => 5,
            Self::Up => 6,
            Self::Down => 7,
            Self::Home => 8,
            Self::End => 9,
            Self::Leave => 10,
            Self::Release(_) => 11,
            Self::Replay(_) => 12,
            Self::Run(_) => 13,
        };
        out.push(tag);
        match self {
            Self::Insert(value) => value.encode(out),
            Self::Release(value) => value.encode(out),
            Self::Replay(value) => value.encode(out),
            Self::Run(value) => value.encode(out),
            _ => {}
        }
    }
}

impl Decode for Outcome {
    fn decode(reader: &mut Reader<'_>) -> Option<Self> {
        Some(match reader.u8()? {
            0 => Self::Nothing,
            1 => Self::Insert(Decode::decode(reader)?),
            2 => Self::Newline,
            3 => Self::Backspace,
            4 => Self::Left,
            5 => Self::Right,
            6 => Self::Up,
            7 => Self::Down,
            8 => Self::Home,
            9 => Self::End,
            10 => Self::Leave,
            11 => Self::Release(Decode::decode(reader)?),
            12 => Self::Replay(Decode::decode(reader)?),
            13 => Self::Run(Decode::decode(reader)?),
            _ => return None,
        })
    }
}
