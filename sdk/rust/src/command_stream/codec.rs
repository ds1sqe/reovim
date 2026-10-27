//! Wire adapters for existing Interface values; no second status model.

use crate::{Decode, Encode, Reader, Typed};
use alloc::vec::Vec;
use reovim_kernel_interface::process::{Error, Read, Status, Stream};
use reovim_kernel_interface::{Field, Ty};

macro_rules! units {
    ($ty:ty, $name:literal, $( $tag:literal => $variant:ident ),+ $(,)?) => {
        impl Typed for $ty {
            fn ty() -> Ty {
                Ty::Choice($name.into(), alloc::vec![$(
                    Field { name: stringify!($variant).into(), ty: Ty::Unit }
                ),+])
            }
        }
        impl Encode for $ty {
            fn encode(&self, out: &mut Vec<u8>) {
                out.push(match self { $( Self::$variant => $tag ),+ });
            }
        }
        impl Decode for $ty {
            fn decode(reader: &mut Reader<'_>) -> Option<Self> {
                match reader.u8()? {
                    $( $tag => Some(Self::$variant), )+
                    _ => None,
                }
            }
        }
    };
}

units!(Stream, "Stream", 0 => Out, 1 => Err);
units!(Error, "ProcessError",
    0 => Denied, 1 => Invalid, 2 => NoSpace, 3 => NotFound, 4 => Io,
    5 => Unsupported, 6 => Gone, 7 => Cancelled, 8 => TimedOut,
);

impl Typed for Read {
    fn ty() -> Ty {
        Ty::Choice(
            "Read".into(),
            alloc::vec![
                Field { name: "Pending".into(), ty: Ty::Unit },
                Field { name: "Data".into(), ty: Ty::Bytes(super::CHUNK) },
                Field { name: "Eof".into(), ty: Ty::Unit },
            ],
        )
    }
}

impl Encode for Read {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Pending => out.push(0),
            Self::Data(bytes) => {
                out.push(1);
                bytes.encode(out);
            }
            Self::Eof => out.push(2),
        }
    }
}

impl Decode for Read {
    fn decode(reader: &mut Reader<'_>) -> Option<Self> {
        match reader.u8()? {
            0 => Some(Self::Pending),
            1 => Some(Self::Data(Vec::<u8>::decode(reader)?)),
            2 => Some(Self::Eof),
            _ => None,
        }
    }
}

impl Typed for Status {
    fn ty() -> Ty {
        Ty::Choice(
            "Status".into(),
            alloc::vec![
                Field { name: "Running".into(), ty: Ty::Unit },
                Field { name: "Exited".into(), ty: Ty::I64 },
                Field { name: "Signalled".into(), ty: Ty::U32 },
                Field { name: "Failed".into(), ty: Error::ty() },
            ],
        )
    }
}

impl Encode for Status {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Running => out.push(0),
            Self::Exited(code) => {
                out.push(1);
                code.encode(out);
            }
            Self::Signalled(signal) => {
                out.push(2);
                signal.encode(out);
            }
            Self::Failed(error) => {
                out.push(3);
                error.encode(out);
            }
        }
    }
}

impl Decode for Status {
    fn decode(reader: &mut Reader<'_>) -> Option<Self> {
        match reader.u8()? {
            0 => Some(Self::Running),
            1 => Some(Self::Exited(i64::decode(reader)?)),
            2 => Some(Self::Signalled(u32::decode(reader)?)),
            3 => Some(Self::Failed(Error::decode(reader)?)),
            _ => None,
        }
    }
}
