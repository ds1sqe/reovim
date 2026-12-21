//! Look ahead only far enough to admit one forced quit during a write.

use super::{Fact, Input, Key, Mode, TYPED};
use crate::{Motion, Quit, Vim, bins, ex_parts, key_of};
use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::ops::Range;

impl Vim {
    /// Which keys to run next when a forced quit can interrupt a save.
    /// Skip plain motions before the range. Run the range through Normal
    /// Vim and check again after it gives back a failed prefix. An empty
    /// range settles a held binding. Use `now` (monotonic nanoseconds)
    /// only when no further press supplies its own timestamp.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let p = Press { key: 0, when: 0, source: NONE };
    /// let keys = "jZQ".chars()
    ///     .map(|c| keyed(Key::Char(c), origin::TYPED, &p))
    ///     .collect();
    /// assert_eq!(Vim::default().forced_quit_keys(&keys, 0), Some(1..3));
    /// ```
    #[must_use]
    pub fn forced_quit_keys(
        &self,
        queue: &VecDeque<Input>,
        now: u64,
    ) -> Option<Range<usize>> {
        if self.mode != Mode::Normal
            || self.pending.key.is_some()
            || self.pending.operator.is_some()
            || self.pending.register.is_some()
            || self.pending.count != 0
            || self.waiting()
        {
            return None;
        }
        queued(self, queue, now)
    }
}

fn queued(
    vim: &Vim,
    queue: &VecDeque<Input>,
    now: u64,
) -> Option<Range<usize>> {
    let mut prefix =
        vim.held.keys.iter().map(typed).collect::<Option<Vec<_>>>()?;
    let due = |by, next: Option<&Input>| {
        let when = next.map_or(now, |input| input.press.when);
        !vim.keymap.in_time(by, when, next.is_some())
    };
    if vim.binding_deadline().is_some_and(|by| due(by, queue.front())) {
        return forced(vim.held.shorter.as_ref()?).then_some(0..0);
    }

    let mut keys = typed_keys(queue, prefix.is_empty()).enumerate();
    let mut start = 0;
    let mut give_back = None;
    // Repeated motions need only one lookup per distinct unbound key.
    let mut motions = Vec::new();
    let command = loop {
        let (at, key) = keys.next()?;
        let key = key?;
        let end = at + 1;
        if prefix.is_empty() && motions.contains(&key) {
            start = end;
            continue;
        }
        if key == Key::Char('q')
            && prefix.is_empty()
            && vim.recording().is_some()
        {
            return None;
        }
        prefix.push(key);
        let input = &queue[at];
        let fact =
            if input.released { Fact::None } else { vim.keymap.fact(&prefix) };
        let by = vim.keymap.deadline(input.press.when);
        let binding = match fact {
            Fact::Prefix => continue,
            Fact::Longer(_) if !due(by, queue.get(end)) => continue,
            Fact::Exact(line) | Fact::Longer(line) => Some(line),
            Fact::None => vim.keymap.bound_head(&prefix).map(|(_, line)| line),
        };
        if let Some(line) = binding {
            break forced(&line).then_some(start..end)?;
        }

        // Only a batch of plain motions still in the queue can be
        // skipped whole. Vim must give back any keys it already holds
        // and any part of the quit before we run the native command.
        let mut native = prefix
            .iter()
            .copied()
            .skip_while(|&key| Motion::of(key, 0).is_some());
        let first = native.next();
        if prefix.len() > 1 && (first.is_some() || !vim.held.keys.is_empty()) {
            give_back.get_or_insert(start..end);
        }
        if let Some(first) = first {
            let rest = native.map(Some).chain(keys.map(|(_, key)| key));
            break start..start + quit_len(first, rest)?;
        }
        if prefix.len() == 1 && !input.released {
            motions.push(key);
        }
        prefix.clear();
        start = end;
    };
    Some(give_back.unwrap_or(command))
}

// A batch given back by Normal Vim can only be at the front. It
// bypasses mapping, but still belongs to whoever typed or fed it.
fn typed_keys(
    queue: &VecDeque<Input>,
    mut front: bool,
) -> impl Iterator<Item = Option<Key>> {
    queue.iter().map(move |input| {
        if !input.released {
            front = false;
        } else if !front {
            return None;
        }
        typed(input)
    })
}

fn typed(input: &Input) -> Option<Key> {
    if input.origin != TYPED {
        return None;
    }
    key_of(&input.press)
}

fn quit_len(
    first: Key,
    mut rest: impl Iterator<Item = Option<Key>>,
) -> Option<usize> {
    if first == Key::Char('Z') {
        return (rest.next()? == Some(Key::Char('Q'))).then_some(2);
    }
    if first != Key::Char(':') {
        return None;
    }
    let mut line = String::new();
    for (at, key) in rest.enumerate() {
        match key? {
            Key::Char(c) => line.push(c),
            Key::Enter | Key::Ctrl('j') => {
                return forced(&line).then_some(at + 2);
            }
            _ => return None,
        }
    }
    None
}

fn forced(line: &str) -> bool {
    let (range, name, bang, tail) = ex_parts(line);
    range.is_empty()
        && tail.is_empty()
        && Quit::command(bins::canonical(name), bang).is_some_and(Quit::forced)
}
