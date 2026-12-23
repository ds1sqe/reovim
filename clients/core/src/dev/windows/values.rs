//! What the cells of a window declare.

use super::{Flags, PanePart, Vec, window};
use reovim_kernel_interface::Decl;

/// What the cell `part` declares: an api with no method, whose first
/// record is the value the cell's bytes encode.
pub(super) fn declared(part: PanePart) -> Vec<Decl> {
    let (api, record) = match part {
        PanePart::Size => ("window_size", "Size"),
        PanePart::View | PanePart::Current => ("window_view", "View"),
        _ => return Vec::new(),
    };
    let mut decl = window::decl();
    decl.api = api.into();
    decl.ver = 1;
    decl.methods.clear();
    decl.records.retain(|(name, _)| name == record);
    alloc::vec![decl]
}

pub(super) fn flags(part: PanePart) -> Flags {
    if part == PanePart::Size {
        return Flags::READ.union(Flags::WRITE);
    }
    Flags::READ
}
