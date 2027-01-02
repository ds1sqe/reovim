//! Lines for `/sys/log` from a turn that may not wait for the server:
//! they are taken at once and sent in later turns, in their order.

use super::{
    Completion, Error, Handle, Host, Op, Out, Rd, RequestId, Rights, Vec,
    VecDeque,
};

/// Lines kept for later. One past them is refused.
const LINES: usize = 64;

#[derive(Default)]
pub(super) struct Posts {
    /// Handles given out here that no server knows.
    open: Vec<Handle>,
    lines: VecDeque<Vec<u8>>,
    /// The server's handle on the log, while there are lines to send.
    log: Option<(Rd, Option<Handle>)>,
    sent: Option<RequestId>,
}

impl Posts {
    fn answered(&mut self, rd: Rd, receipt: Option<Completion>) {
        let Some(receipt) = receipt else { return };
        self.sent = None;
        match receipt.result {
            Ok(Out::Handle(h)) => self.log = Some((rd, Some(h))),
            Ok(_) => {}
            // The log refuses: nothing kept for it will be taken.
            Err(_) => self.lines.clear(),
        }
    }
}

impl Host {
    /// A handle on the log that takes lines without waiting, where `rd`
    /// is the log and an ask would wait.
    pub(super) fn posts(&self, rd: Rd, rights: Rights) -> Option<Handle> {
        let log = self.state.borrow().fixed.log;
        if rights != Rights::WRITE || log != Some(rd) {
            return None;
        }
        if !self.in_frame() && !self.waits_bounded() && !self.starts() {
            return None;
        }
        let mut state = self.state.borrow_mut();
        let h = Handle(state.next_handle);
        state.next_handle += 1;
        let mut posts = self.posts.borrow_mut();
        posts.open.push(h);
        posts.log.get_or_insert((rd, None));
        Some(h)
    }

    /// `bytes` kept for the log, where `h` came from [`Self::posts`].
    pub(super) fn posted(
        &self,
        h: Handle,
        bytes: &[u8],
    ) -> Option<Result<Out, Error>> {
        let mut posts = self.posts.borrow_mut();
        if !posts.open.contains(&h) {
            return None;
        }
        if posts.lines.len() == LINES {
            return Some(Err(Error::Busy));
        }
        posts.lines.push_back(bytes.to_vec());
        // Lines written before may have closed the server's handle.
        if let Some(rd) = self.state.borrow().fixed.log {
            posts.log.get_or_insert((rd, None));
        }
        let taken = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        Some(Ok(Out::Len(taken)))
    }

    /// Whether `h` came from [`Self::posts`]. It is gone after this, and
    /// its lines are sent.
    pub(super) fn post_closed(&self, h: Handle) -> bool {
        let mut posts = self.posts.borrow_mut();
        let Some(at) = posts.open.iter().position(|held| *held == h) else {
            return false;
        };
        posts.open.remove(at);
        drop(posts);
        self.send_posts();
        true
    }

    /// Lines sent now, as long as the server answers. Those of a frame or
    /// a silent server stay for later turns.
    fn send_posts(&self) {
        if self.in_frame() || self.silent() || self.starts() {
            return;
        }
        while self.posts.borrow().log.is_some() && self.answers() {
            self.poll_posts();
            self.wait_turn();
        }
    }

    /// One step: the log opened, a line written, the log closed.
    pub(super) fn poll_posts(&self) {
        let mut posts = self.posts.borrow_mut();
        let Some((rd, h)) = posts.log else { return };
        if let Some(id) = posts.sent {
            let receipt = self.wire.borrow_mut().take_completion(id);
            return posts.answered(rd, receipt);
        }
        let op = match (h, posts.lines.front()) {
            (None, Some(_)) => Op::Open { rd, rights: Rights::WRITE },
            (Some(h), Some(line)) => {
                Op::Write { h, at: 0, bytes: line.clone() }
            }
            (Some(h), None) => Op::Close { h },
            (None, None) => {
                posts.log = None;
                return;
            }
        };
        let (writes, closes) =
            (matches!(op, Op::Write { .. }), matches!(op, Op::Close { .. }));
        let Ok(id) = self.wire.borrow_mut().submit_owned(op) else { return };
        posts.sent = Some(id);
        if writes {
            posts.lines.pop_front();
        }
        if closes {
            posts.log = Some((rd, None));
        }
    }
}
