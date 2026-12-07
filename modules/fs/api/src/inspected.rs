//! Wire reply for a live filesystem entry.

use alloc::vec::Vec;
use reovim_kernel_interface::{Field, Ty};
use reovim_sdk::{Decode, Encode, Reader, Typed};

use crate::entry::Identity;

/// The kind found by following the registered path.
///
/// ```
/// use reovim_fs_api::entry::{Entry, Identity};
/// use reovim_sdk::{decode, encode};
/// let file = Entry::File(Identity { device: 3, number: 14 });
/// assert_eq!(decode::<Entry>(&encode(&file)), Ok(file));
/// assert_eq!(decode::<Entry>(&encode(&Entry::Special)), Ok(Entry::Special));
/// ```
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// A regular file which can identify a loaded Buffer.
    ///
    /// ```
    /// use reovim_fs_api::entry::{Entry, Identity};
    /// let id = Identity { device: 1, number: 27 };
    /// assert_eq!(Entry::File(id.clone()), Entry::File(id));
    /// ```
    File(Identity),
    /// A directory, including a directory reached through a symlink.
    ///
    /// ```
    /// use reovim_fs_api::entry::{Entry, Identity};
    /// let id = Identity { device: 1, number: 27 };
    /// assert_ne!(Entry::Directory(id.clone()), Entry::File(id));
    /// ```
    Directory(Identity),
    /// A present device, FIFO, socket or other unsupported file type.
    ///
    /// ```
    /// use reovim_fs_api::entry::Entry;
    /// let observed = Ok::<_, reovim_kernel_interface::Error>(Entry::Special);
    /// assert_ne!(observed, Err(reovim_kernel_interface::Error::Gone));
    /// ```
    Special,
}

impl Typed for Entry {
    fn ty() -> Ty {
        Ty::Choice(
            "entry.Entry".into(),
            alloc::vec![
                Field { name: "File".into(), ty: Identity::ty() },
                Field { name: "Directory".into(), ty: Identity::ty() },
                Field { name: "Special".into(), ty: Ty::Unit },
            ],
        )
    }
}

impl Encode for Entry {
    fn encode(&self, out: &mut Vec<u8>) {
        let (tag, id) = match self {
            Self::File(id) => (0, Some(id)),
            Self::Directory(id) => (1, Some(id)),
            Self::Special => (2, None),
        };
        out.push(tag);
        if let Some(id) = id {
            id.encode(out);
        }
    }
}

impl Decode for Entry {
    fn decode(r: &mut Reader<'_>) -> Option<Self> {
        match r.u8()? {
            0 => Some(Self::File(Identity::decode(r)?)),
            1 => Some(Self::Directory(Identity::decode(r)?)),
            2 => Some(Self::Special),
            _ => None,
        }
    }
}
