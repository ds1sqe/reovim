//! Replay accepted scalars without lending state across exact syntax reads.
use alloc::string::String;
use reovim_client_api::pairs::{PairDecision, PairKey};
use reovim_kernel_interface::Error;
use reovim_syntax_api::view::Nodes;

use crate::policy::State;

pub struct Pending {
    base: State,
    keys: String,
    at: u64,
    anchors: usize,
    pub generation: u64,
    replay: Option<Replay>,
}

struct Replay {
    state: State,
    offset: usize,
}

impl Pending {
    pub const fn new(base: State, at: u64) -> Self {
        Self {
            base,
            keys: String::new(),
            at,
            anchors: 0,
            generation: 0,
            replay: None,
        }
    }

    pub fn accepted(&mut self, key: &PairKey) -> Result<(), Error> {
        let scalar = u32::try_from(key.scalar)
            .ok()
            .and_then(char::from_u32)
            .ok_or(Error::Invalid)?;
        if key.at != self.at + self.keys.len() as u64
            || key.cursor != key.at + scalar.len_utf8() as u64
        {
            return Err(Error::Stale);
        }
        let anchor = usize::from(opener(scalar));
        if self.keys.len() + scalar.len_utf8() > 1 << 20
            || self.anchors + anchor + self.base.owned() > 64
        {
            return Err(Error::NoSpace);
        }
        self.keys.push(scalar);
        self.anchors += anchor;
        self.generation = key.generation;
        self.replay = None;
        Ok(())
    }

    pub fn key(
        &mut self,
        draft: reovim_kernel_interface::Rd,
    ) -> Result<PairKey, Error> {
        let replay = self.replay.get_or_insert_with(|| Replay {
            state: self.base.clone(),
            offset: 0,
        });
        let scalar =
            self.keys[replay.offset..].chars().next().ok_or(Error::Invalid)?;
        let at = self.at + replay.offset as u64;
        Ok(PairKey {
            draft,
            at,
            cursor: at,
            scalar: u64::from(scalar),
            generation: self.generation,
        })
    }

    pub fn advance(
        &mut self,
        key: &PairKey,
        nodes: Option<&Nodes>,
    ) -> Result<bool, Error> {
        let replay = self.replay.as_mut().ok_or(Error::Invalid)?;
        replay.state.replay(key, nodes)?;
        let scalar = char::from_u32(
            u32::try_from(key.scalar).map_err(|_| Error::Invalid)?,
        )
        .ok_or(Error::Invalid)?;
        replay.offset += scalar.len_utf8();
        Ok(replay.offset == self.keys.len())
    }

    pub fn finish(self, bytes: &[u8]) -> Result<(State, PairDecision), Error> {
        let state = self.replay.ok_or(Error::Invalid)?.state;
        let mut reply = state.difference(bytes)?;
        reply.generation = self.generation;
        Ok((state, reply))
    }
}

pub const fn opener(scalar: char) -> bool {
    matches!(scalar, '(' | '[' | '{' | '<' | '\'' | '"')
}
