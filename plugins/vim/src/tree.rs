//! A tree object waits without lending the engine to its provider.

use alloc::string::String;
use alloc::vec::Vec;

use crate::operator::{Extent, Motion, Span};
use crate::{Effect, Vim};

/// One read over the shared draft syntax view. Byte ranges are exclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeWant {
    pub epoch: u64,
    pub at: usize,
    pub selection: Option<(usize, usize)>,
    /// A repeated Visual object must strictly enclose the selection.
    pub grow: bool,
    pub capture: &'static str,
    pub count: usize,
    pub from: usize,
    pub to: usize,
    /// A second read inside the selected outer object finds its inner.
    pub inside: bool,
}

/// A provider's whole capture, checked against the engine's current text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeObject {
    pub at: usize,
    pub end: usize,
    pub kind: String,
}

#[derive(Debug)]
pub struct Waiting {
    want: TreeWant,
    inner: bool,
    kind: char,
    n: usize,
    visual: bool,
    fed: (bool, bool),
}

const fn family(kind: char) -> Option<&'static str> {
    Some(match kind {
        'f' => "function",
        'c' => "class",
        'a' => "parameter",
        'o' => "conditional",
        'l' => "loop",
        '/' => "comment",
        't' => "tag",
        '<' => "angle",
        _ => return None,
    })
}

impl Vim {
    pub(crate) fn tree_wanting(
        &mut self,
        inner: bool,
        kind: char,
        n: usize,
        visual: bool,
    ) -> Option<Effect> {
        if matches!(self.tree_answer, Answer::Ready(_)) {
            return None;
        }
        let capture = family(kind)?;
        let selection = visual.then(|| {
            let (lo, hi) = (
                self.window.anchor.min(self.window.cursor),
                self.window.anchor.max(self.window.cursor),
            );
            (lo, self.forward_char(hi))
        });
        let strict = selection
            .filter(|selection| Some(*selection) == self.tree_selected);
        let count = if visual {
            n
        } else {
            self.pending
                .operator
                .map_or(1, |(_, count)| count.max(1))
                .saturating_mul(n)
        };
        let (from, to) = strict.unwrap_or_else(|| {
            (self.window.cursor, self.forward_char(self.window.cursor))
        });
        let want = TreeWant {
            epoch: self.continuing(),
            at: self.window.cursor,
            selection,
            grow: strict.is_some(),
            capture,
            count,
            from,
            to,
            inside: false,
        };
        self.tree_wait = Some(Waiting {
            want: want.clone(),
            inner,
            kind,
            n,
            visual,
            fed: (self.macros.fed, self.repeat.replaying),
        });
        Some(Effect::Tree(want))
    }

    /// The outstanding request, retained unchanged while a read is busy.
    #[must_use]
    pub fn tree_wants(&self) -> Option<TreeWant> {
        self.tree_wait.as_ref().map(|wait| wait.want.clone())
    }

    /// Resume only the current epoch. `None` means no provider or query;
    /// it uses an existing text object where that kind has one.
    pub fn tree_found(
        &mut self,
        epoch: u64,
        objects: Option<&[TreeObject]>,
    ) -> Effect {
        let Some(mut waiting) = self.tree_wait.take() else {
            return Effect::Nothing;
        };
        if epoch != waiting.want.epoch {
            self.tree_wait = Some(waiting);
            return Effect::Nothing;
        }
        let selection = waiting.visual.then(|| {
            (
                self.window.anchor.min(self.window.cursor),
                self.forward_char(self.window.anchor.max(self.window.cursor)),
            )
        });
        let current = self.window.cursor == waiting.want.at
            && selection == waiting.want.selection;
        let valid_object =
            |object: &TreeObject| object.valid(&self.buffer_state.text);
        let valid = current
            && objects.is_none_or(|objects| objects.iter().all(valid_object));
        if !valid {
            self.interrupted();
            return Effect::Nothing;
        }
        let span =
            objects.and_then(|objects| self.tree_span(&waiting, objects));
        if let Some((from, to, _)) = span
            && waiting.inner
            && !waiting.want.inside
            && waiting.want.capture != "angle"
        {
            waiting.want.from = from;
            waiting.want.to = to;
            waiting.want.inside = true;
            let want = waiting.want.clone();
            self.tree_wait = Some(waiting);
            return Effect::Tree(want);
        }
        self.tree_answer = Answer::Ready(span);
        let fed = core::mem::replace(&mut self.macros.fed, waiting.fed.0);
        let was = core::mem::replace(&mut self.repeat.replaying, waiting.fed.1);
        let before = self.position();
        let effect = if waiting.visual {
            let Waiting { inner, kind, n, .. } = waiting;
            self.refusable(|vim| vim.extend(inner, kind, n))
        } else {
            self.motion(
                Motion::Object { inner: waiting.inner, kind: waiting.kind },
                waiting.n,
            )
        };
        self.tree_answer = Answer::Fresh;
        let effect = self.around(before, false, effect);
        self.macros.fed = fed;
        self.repeat.replaying = was;
        if waiting.visual && effect == Effect::Moved {
            self.tree_selected = Some((
                self.window.anchor.min(self.window.cursor),
                self.forward_char(self.window.anchor.max(self.window.cursor)),
            ));
        }
        if span.is_none() && !matches!(waiting.kind, '<') {
            self.ring();
        }
        effect
    }

    fn tree_span(
        &self,
        waiting: &Waiting,
        objects: &[TreeObject],
    ) -> Option<Span> {
        let request = &waiting.want;
        if request.inside {
            return inner_span(objects, request);
        }
        let matches = |object: &&TreeObject| {
            object.matches(request.capture, ".outer", &self.buffer_state.text)
                && object.contains(request.from, request.to)
                && (waiting.inner
                    || !request.grow
                    || request.selection != Some((object.at, object.end)))
        };
        let mut choices: Vec<_> = objects.iter().filter(matches).collect();
        choices.sort_by_key(|object| (object.end - object.at, object.at));
        choices.dedup_by_key(|object| (object.at, object.end));
        let skip = usize::from(waiting.inner && request.grow);
        let object = enclosing(
            &choices,
            request.count.saturating_sub(1).saturating_add(skip),
        )?;
        if waiting.inner && request.capture == "angle" {
            Some(self.inner_block(object.at + 1, object.end - 1))
        } else {
            Some((object.at, object.end, Extent::Exclusive))
        }
    }
}

impl Waiting {
    pub(crate) const fn epoch(&self) -> u64 {
        self.want.epoch
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Answer {
    #[default]
    Fresh,
    Ready(Option<Span>),
}

impl TreeObject {
    const fn valid(&self, text: &str) -> bool {
        self.at <= self.end
            && self.end <= text.len()
            && text.is_char_boundary(self.at)
            && text.is_char_boundary(self.end)
    }

    const fn contains(&self, from: usize, to: usize) -> bool {
        self.at <= from && self.end >= to
    }

    const fn within(&self, from: usize, to: usize) -> bool {
        self.at >= from && self.end <= to
    }

    fn matches(&self, family: &str, suffix: &str, text: &str) -> bool {
        if family == "angle" {
            let text = &text[self.at..self.end];
            return text.starts_with('<') && text.ends_with('>');
        }
        self.kind.strip_prefix(family) == Some(suffix)
    }
}

fn enclosing<'a>(
    choices: &[&'a TreeObject],
    mut depth: usize,
) -> Option<&'a TreeObject> {
    let mut selected: Option<&TreeObject> = None;
    for object in choices {
        if selected
            .is_some_and(|previous| !object.contains(previous.at, previous.end))
        {
            continue;
        }
        selected = Some(object);
        if depth == 0 {
            return selected;
        }
        depth -= 1;
    }
    None
}

fn nested(
    object: &TreeObject,
    objects: &[TreeObject],
    request: &TreeWant,
) -> bool {
    objects.iter().any(|outer| {
        outer.kind.strip_prefix(request.capture) == Some(".outer")
            && outer.within(request.from, request.to)
            && (outer.at, outer.end) != (request.from, request.to)
            && outer.contains(object.at, object.end)
            && (outer.at, outer.end) != (object.at, object.end)
    })
}

fn inner_span(objects: &[TreeObject], request: &TreeWant) -> Option<Span> {
    let matches = |object: &&TreeObject| {
        object.kind.strip_prefix(request.capture) == Some(".inner")
            && object.within(request.from, request.to)
            && !nested(object, objects, request)
    };
    let mut choices: Vec<_> = objects.iter().filter(matches).collect();
    choices.sort_by_key(|object| (object.end - object.at, object.at));
    let contains =
        |object: &&&TreeObject| object.contains(request.at, request.at + 1);
    let first = || choices.iter().min_by_key(|object| object.at).copied();
    let object = choices.iter().find(contains).copied().or_else(first)?;
    Some((object.at, object.end, Extent::Exclusive))
}
