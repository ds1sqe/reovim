//! Edits and steps that name the head this Client saw. An older Server
//! answers no revision to an edit, and its undo takes any head: there a
//! draft goes on with the revision it predicts.

use reovim_kernel_interface::{Calls, Error, Handle, Hash, Op};
use reovim_sdk::encode;
use reovim_text_api::{history, seen, text};

/// The api that a Buffer with `apis` is edited by.
pub(super) fn api(apis: &[Hash]) -> Hash {
    let new = seen::hash();
    if apis.contains(&new) { new } else { text::hash() }
}

/// The method of [`api`] that takes many edits: both have it at 1.
pub(super) fn many(h: Handle, api: Hash, many: &text::Many) -> Op {
    Op::Call { h, api, method: 1, input: encode(many) }
}

pub(super) fn sent(
    mut ctx: &dyn Calls,
    h: Handle,
    api: Hash,
    many: text::Many,
) -> Result<Option<u64>, Error> {
    if api == seen::hash() {
        return seen::Call(&mut ctx, h).replace_many(many).map(Some);
    }
    text::Call(&mut ctx, h).replace_many(many).map(|()| None)
}

pub(super) fn step(h: Handle, api: Hash, expected: u64, back: bool) -> Op {
    if api == seen::hash() {
        let input = encode(&seen::Step { expected, back });
        return Op::Call { h, api, method: 0, input };
    }
    let method = if back { 2 } else { 3 };
    Op::Call { h, api: history::hash(), method, input: encode(&()) }
}
