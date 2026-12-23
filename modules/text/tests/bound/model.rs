//! Seeded edits, moves, saves, discards, reloads and further handles
//! opened and closed at a byte limit, each step compared with a list
//! that never forgets a state.

use std::collections::BTreeSet;

use reovim_text_api::recovery::{Guard, Restore, hash};

use super::{
    DONE, Handle, INVALID, Op, Out, Reply, Rig, Rights, encode, goto, reloaded,
};
use crate::{Error, Rd};

const LIMIT: usize = 90;

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

struct State {
    parent: usize,
    text: String,
    discarded: bool,
}

struct Model {
    /// Every state ever made; revision `n` is at `n`.
    ever: Vec<State>,
    kept: BTreeSet<usize>,
    head: usize,
    published: usize,
    saving: Option<(Handle, usize)>,
    /// The links' handles, and the head and published revision each
    /// was opened on.
    links: Vec<(Handle, usize, usize)>,
}

impl Model {
    fn held(&self) -> usize {
        self.kept.iter().map(|id| self.ever[*id].text.len()).sum()
    }

    /// The closest kept ancestor, 0 for none, and whether a discard
    /// lies on the way there.
    fn parent(&self, id: usize) -> (usize, bool) {
        let State { mut parent, mut discarded, .. } = self.ever[id];
        while parent != 0 && !self.kept.contains(&parent) {
            discarded |= self.ever[parent].discarded;
            parent = self.ever[parent].parent;
        }
        (parent, discarded)
    }

    /// `text` as a new state where the oldest ones that may go make
    /// room for it; false, with nothing changed, where they cannot.
    fn made(&mut self, text: String) -> bool {
        let mut left = LIMIT - self.held();
        let saving = self.saving.map_or(0, |(_, id)| id);
        let mut pinned = vec![self.head, self.published, saving];
        let valid = self.links.iter().filter(|on| on.2 == self.published);
        pinned.extend(valid.map(|on| on.1));
        let size = |id: usize| self.ever[id].text.len();
        let goes = |id: &usize| {
            let short = left < text.len();
            left += usize::from(short) * size(*id);
            short
        };
        let free = |id: &usize| !pinned.contains(id) && size(*id) != 0;
        let kept = self.kept.iter().copied();
        let going: Vec<_> = kept.filter(free).take_while(goes).collect();
        if left < text.len() {
            return false;
        }
        self.kept.retain(|id| !going.contains(id));
        self.ever.push(State { parent: self.head, text, discarded: false });
        self.head = self.ever.len() - 1;
        self.kept.insert(self.head)
    }
}

struct Run {
    rig: Rig,
    source: Rd,
    h: Handle,
    model: Model,
    dice: Dice,
}

impl Run {
    fn new(seed: u64) -> Self {
        let rig = Rig::with_limit("bound-model", LIMIT);
        let source = rig.file("f", b"opened");
        let h = rig.open(rig.buffer(source), Rights::READ | Rights::WRITE);
        let first = |text: &str| State {
            parent: 0,
            text: text.into(),
            discarded: false,
        };
        let model = Model {
            ever: vec![first(""), first("opened")],
            kept: BTreeSet::from([1]),
            head: 1,
            published: 1,
            saving: None,
            links: Vec::new(),
        };
        let dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        Self { rig, source, h, model, dice }
    }

    fn edit(&mut self) {
        let mut text = self.model.ever[self.model.head].text.clone();
        let at = self.dice.below(text.len() + 1);
        let len = self.dice.below((text.len() - at).min(20) + 1);
        let new = &"abcdefghijklmnopq"[..self.dice.below(17)];
        text.replace_range(at..at + len, new);
        let reply = self.rig.replace(self.h, at as u64, len as u64, new);
        let made = self.model.made(text);
        let full = Reply::err(Error::NoSpace);
        assert_eq!(reply, if made { DONE } else { full });
    }

    fn undo(&mut self) {
        let (parent, _) = self.model.parent(self.model.head);
        let reply = self.rig.history(self.h, 2, Vec::new());
        assert_eq!(reply, if parent == 0 { INVALID } else { DONE });
        if parent != 0 {
            self.model.head = parent;
        }
    }

    fn redo(&mut self) {
        let model = &mut self.model;
        let child = |id: &&usize| model.parent(**id).0 == model.head;
        let newest = model.kept.iter().rev().find(child).copied();
        let open = newest.filter(|id| !model.parent(*id).1);
        let reply = self.rig.history(self.h, 3, Vec::new());
        assert_eq!(reply, if open.is_some() { DONE } else { INVALID });
        model.head = open.unwrap_or(model.head);
    }

    /// `goto`, or a discard, to any revision ever given.
    fn moved(&mut self, discard: bool) {
        let target = 1 + self.dice.below(self.model.ever.len() - 1);
        let kept = self.model.kept.contains(&target);
        let expected = if kept { DONE } else { INVALID };
        if discard {
            self.saved();
            let guard = self.guard();
            let input = encode(&Restore { guard, target: target as u64 });
            let op = Op::Call { h: self.h, api: hash(), method: 2, input };
            assert_eq!(self.rig.submit(op), expected);
        } else {
            assert_eq!(goto(&self.rig, self.h, target as u64), expected);
        }
        if !kept {
            return;
        }
        let model = &mut self.model;
        let mut at = if discard { model.head } else { 0 };
        while at != 0 && model.parent(at).0 != target {
            at = model.parent(at).0;
        }
        model.ever[at].discarded = true;
        model.head = target;
    }

    const fn guard(&self) -> Guard {
        let (head, published) = (self.model.head, self.model.published);
        let (head, published) = (head as u64, published as u64);
        Guard { source: self.source, head, published }
    }

    fn save(&mut self) {
        if self.model.saving.is_none() {
            let head = self.model.head;
            let job = self.rig.start_save(self.h, head as u64);
            self.model.saving = Some((job, head));
        }
    }

    fn saved(&mut self) {
        let Some((job, revision)) = self.model.saving.take() else { return };
        let status = self.rig.finish_save(job);
        assert_eq!(
            (status.error.as_str(), status.revision),
            ("", revision as u64)
        );
        assert_eq!(
            self.rig.disk("f"),
            self.model.ever[revision].text.as_bytes()
        );
        self.model.published = revision;
        self.rig.ok(Op::Close { h: job });
    }

    fn reload(&mut self) {
        self.saved();
        let text = format!("r{}", self.dice.below(1000));
        if text.len() > LIMIT - self.model.held() {
            return;
        }
        self.rig.file("f", text.as_bytes());
        let status = reloaded(&self.rig, self.h, 1, encode(&self.guard()));
        assert_eq!(status.error, "");
        assert!(self.model.made(text));
        self.model.published = self.model.head;
    }

    /// One more handle that keeps what it is opened on, or one closed.
    fn link(&mut self) {
        let Model { head, published, links, .. } = &mut self.model;
        let at = self.dice.below(4);
        if at < links.len() {
            self.rig.ok(Op::Close { h: links.remove(at).0 });
        } else {
            let buffer = self.rig.buffer(self.source);
            let h = self.rig.open(buffer, Rights::READ | Rights::LINK);
            links.push((h, *head, *published));
        }
    }

    fn step(&mut self) {
        match self.dice.below(23) {
            0..=9 => self.edit(),
            10..=12 => self.undo(),
            13 | 14 => self.redo(),
            15 => self.moved(false),
            16 => self.moved(true),
            17 => self.save(),
            18 => self.saved(),
            19..=21 => self.link(),
            _ => self.reload(),
        }
    }

    fn check(&self) {
        let model = &self.model;
        let (nodes, head, published) = self.rig.tree(self.h);
        assert_eq!(head, model.head as u64);
        assert_eq!(published, model.published as u64);
        let several = |label: &str| label == reovim_text_api::SEVERAL;
        let node = |n: &(u64, u64, String)| (n.0, n.1, several(&n.2));
        let nodes: Vec<_> = nodes.iter().map(node).collect();
        let node = |id: &usize| {
            let (parent, _) = model.parent(*id);
            let passes = model.ever[*id].parent != parent;
            (*id as u64, parent as u64, passes)
        };
        let kept: Vec<_> = model.kept.iter().map(node).collect();
        assert_eq!(nodes, kept);
        let read = self.rig.ok(Op::Read { h: self.h, at: 0, len: 256 });
        let text = model.ever[model.head].text.clone();
        assert_eq!(read, Out::Bytes(text.into_bytes()));
    }
}

#[test]
fn seeded_edits_at_a_byte_limit_match_a_history_that_never_forgets() {
    let mut dropped = 0;
    for seed in 1..=20 {
        let mut run = Run::new(seed);
        for step in 0..400 {
            println!("seed {seed} step {step}");
            run.step();
            run.check();
        }
        run.saved();
        dropped += run.model.ever.len() - 1 - run.model.kept.len();
    }
    assert!(dropped > 1000, "only {dropped} states made way");
}
