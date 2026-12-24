//! Cache semantic runs independently of focus, cursor and theme data.

use alloc::vec::Vec;
use reovim_client_api::{
    NONE,
    chrome::{regions, view_options},
    draft, looks,
    windows::windows::{Facts, Segment},
};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_syntax_api::view;

use crate::{seed, stack};

#[derive(Default)]
pub struct State {
    ready: Option<Ready>,
    seeds: Vec<Seed>,
}

struct Ready {
    over: Rd,
    generation: u64,
    segments: Vec<Segment>,
    // Errors remember the warning, but never make a refresh ready.
    items: Result<Vec<looks::Look>, Error>,
}

struct Seed {
    over: Rd,
    generation: u64,
    at: u64,
    syntax_generation: u64,
    prefix_brackets: usize,
    items: Vec<stack::Opening>,
}

impl State {
    pub fn read(
        &mut self,
        ctx: &dyn Calls,
        facts: Facts,
        range: &looks::Range,
    ) -> Result<looks::Runs, Error> {
        if !enabled(ctx, range.window)? {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        }
        if self
            .ready
            .as_ref()
            .is_some_and(|ready| ready.matches(&facts) && ready.items.is_ok())
        {
            return Ok(self.answer(&facts, range, true));
        }
        match self.refresh(ctx, &facts) {
            Ok((items, bounded)) => {
                self.remember(ctx, &facts, items, bounded);
                Ok(self.answer(&facts, range, true))
            }
            Err(Error::Busy | Error::Stale) => {
                Ok(self.answer(&facts, range, false))
            }
            Err(error) => Ok(self.failed(ctx, facts, range, error)),
        }
    }

    fn failed(
        &mut self,
        ctx: &dyn Calls,
        facts: Facts,
        range: &looks::Range,
        error: Error,
    ) -> looks::Runs {
        let told = self.ready.as_ref().is_some_and(|ready| {
            ready.matches(&facts) && ready.items.as_ref().err() == Some(&error)
        });
        // Told in a later turn, once the log can be reached.
        if !told && refused(ctx, error) == Err(Error::Busy) {
            return self.answer(&facts, range, false);
        }
        self.ready = Some(Ready {
            over: facts.over,
            generation: facts.generation,
            segments: facts.segments,
            items: Err(error),
        });
        looks::Runs { items: Vec::new(), settled: true }
    }

    fn remember(
        &mut self,
        ctx: &dyn Calls,
        facts: &Facts,
        items: Vec<looks::Look>,
        bounded: bool,
    ) {
        self.ready = Some(Ready {
            over: facts.over,
            generation: facts.generation,
            segments: facts.segments.clone(),
            items: Ok(items),
        });
        if bounded {
            let _ = report(ctx, 4, "bracket/depth or visible-segment bound");
        }
    }

    fn answer(
        &self,
        facts: &Facts,
        range: &looks::Range,
        settled: bool,
    ) -> looks::Runs {
        let items = self
            .ready
            .as_ref()
            .filter(|r| {
                r.over == facts.over && r.generation == facts.generation
            })
            .and_then(|r| r.items.as_ref().ok())
            .map(|items| {
                items
                    .iter()
                    .filter(|v| v.from < range.to && v.to > range.from)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        looks::Runs { items, settled }
    }

    fn refresh(
        &mut self,
        ctx: &dyn Calls,
        facts: &Facts,
    ) -> Result<(Vec<looks::Look>, bool), Error> {
        if facts.segments.is_empty() {
            return Ok((Vec::new(), false));
        }
        let draft = ctx.open(facts.over, Rights::READ)?;
        let answer = self.render(ctx, facts, draft);
        ops::close(ctx, draft)?;
        answer
    }

    fn render(
        &mut self,
        ctx: &dyn Calls,
        facts: &Facts,
        draft: Handle,
    ) -> Result<(Vec<looks::Look>, bool), Error> {
        generation(ctx, draft, facts.generation)?;
        let rd = ops::lookup(ctx, facts.over, "syntax")?;
        let h = ctx.open(rd, Rights::READ)?;
        let answer = syntax(self, ctx, facts, draft, h);
        ops::close(ctx, h)?;
        generation(ctx, draft, facts.generation)?;
        answer
    }

    fn seed(
        &mut self,
        ctx: &dyn Calls,
        facts: &Facts,
        draft: Handle,
        (syntax, generation): (Handle, u64),
        at: u64,
        limit: usize,
    ) -> Result<Option<&Seed>, Error> {
        self.seeds.retain(|s| s.at != at || s.syntax_generation == generation);
        if let Some(index) = self.seeds.iter().position(|seed| seed.at == at) {
            let seed = &self.seeds[index];
            return Ok((seed.prefix_brackets <= limit).then_some(seed));
        }
        let nodes = view::Call(&mut &*ctx, syntax).node(at)?;
        if nodes.generation != generation {
            return Err(Error::Stale);
        }
        let from = seed::start(at, &nodes)?;
        let mut items = seed::read(ctx, draft, from, &nodes)?;
        let Some(prefix_brackets) = replay(
            ctx,
            draft,
            (syntax, generation),
            view::Range { from, to: at },
            limit,
            &mut items,
        )?
        else {
            return Ok(None);
        };
        self.seeds.push(Seed {
            over: facts.over,
            generation: facts.generation,
            at,
            syntax_generation: generation,
            prefix_brackets,
            items,
        });
        Ok(self.seeds.last())
    }
}

fn replay(
    ctx: &dyn Calls,
    draft: Handle,
    (syntax, generation): (Handle, u64),
    range: view::Range,
    limit: usize,
    items: &mut Vec<stack::Opening>,
) -> Result<Option<usize>, Error> {
    if range.from == range.to {
        return Ok(Some(0));
    }
    let (from, to) = (range.from, range.to);
    let prefix = view::Call(&mut &*ctx, syntax).tokens(range)?;
    if !prefix.settled {
        return Err(Error::Busy);
    }
    if prefix.generation != generation {
        return Err(Error::Stale);
    }
    let (tokens, exhausted) =
        brackets(ctx, draft, from, to, &prefix.items, limit)?;
    if exhausted {
        return Ok(None);
    }
    for &(at, byte) in &tokens {
        if stack::step(items, at, byte).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(tokens.len()))
}

fn syntax(
    state: &mut State,
    ctx: &dyn Calls,
    facts: &Facts,
    draft: Handle,
    syntax: Handle,
) -> Result<(Vec<looks::Look>, bool), Error> {
    let (ranges, mut bounded) = segments(&facts.segments)?;
    state.seeds.retain(|seed| {
        seed.over == facts.over
            && seed.generation == facts.generation
            && ranges.iter().any(|(from, _)| *from == seed.at)
    });
    let mut items = Vec::new();
    let mut remaining = stack::BRACKETS;
    for (from, to) in ranges {
        if remaining == 0 {
            return Ok((items, true));
        }
        let captures =
            view::Call(&mut &*ctx, syntax).tokens(view::Range { from, to })?;
        if !captures.settled {
            return Err(Error::Busy);
        }
        if !captures.items.iter().any(bracket_capture) {
            continue;
        }
        let Some(seed) = state.seed(
            ctx,
            facts,
            draft,
            (syntax, captures.generation),
            from,
            remaining,
        )?
        else {
            return Ok((items, true));
        };
        let limit = remaining - seed.prefix_brackets;
        let (tokens, exhausted) =
            brackets(ctx, draft, from, to, &captures.items, limit)?;
        bounded |= exhausted;
        remaining = limit - tokens.len();
        // shortcut: reset between injections once syntax exposes their ranges.
        // A matcher can lose its host depth at a clipped injection. An
        // injected invocation with ERROR ancestry can return no colour.
        let painted = stack::paint(&seed.items, &tokens);
        items.extend(painted.items);
        if painted.bounded || exhausted {
            return Ok((items, true));
        }
    }
    Ok((items, bounded))
}

impl Ready {
    fn matches(&self, facts: &Facts) -> bool {
        self.over == facts.over
            && self.generation == facts.generation
            && self.segments == facts.segments
    }
}

fn enabled(ctx: &dyn Calls, window: Rd) -> Result<bool, Error> {
    let rd = ops::lookup(ctx, window, "context")?;
    let context: regions::Context = decode(&ops::bytes(ctx, rd)?)?;
    if context.options == NONE {
        return Ok(true);
    }
    let h = ctx.open(context.options, Rights::READ)?;
    let answer = view_options::Call(&mut &*ctx, h).snapshot();
    ops::close(ctx, h)?;
    Ok(answer?.paint_brackets)
}

fn generation(
    ctx: &dyn Calls,
    draft: Handle,
    expected: u64,
) -> Result<(), Error> {
    if draft::Call(&mut &*ctx, draft).generation()? != expected {
        return Err(Error::Stale);
    }
    Ok(())
}

fn segments(segments: &[Segment]) -> Result<(Vec<(u64, u64)>, bool), Error> {
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    for segment in segments {
        if segment.to < segment.from {
            return Err(Error::Invalid);
        }
        if let Some(last) = ranges.last_mut().filter(|v| v.1 == segment.from) {
            last.1 = segment.to;
            continue;
        }
        if ranges.len() == 4 {
            return Ok((ranges, true));
        }
        ranges.push((segment.from, segment.to));
    }
    Ok((ranges, false))
}

fn bracket_capture(capture: &view::Capture) -> bool {
    capture.len == 1
        && (capture.kind == "punctuation.bracket"
            || capture.kind.starts_with("punctuation.bracket."))
}

fn brackets(
    ctx: &dyn Calls,
    draft: Handle,
    from: u64,
    to: u64,
    captures: &[view::Capture],
    limit: usize,
) -> Result<(Vec<(u64, u8)>, bool), Error> {
    let mut positions: Vec<u64> = captures
        .iter()
        .filter(|c| bracket_capture(c))
        .map(|c| c.at)
        .filter(|at| (from..to).contains(at))
        .collect();
    positions.sort_unstable();
    positions.dedup();
    let bounded = positions.len() > limit;
    positions.truncate(limit);
    let mut result = Vec::new();
    for group in positions.chunk_by(|a, b| b - a <= 8) {
        append(ctx, draft, group, &mut result)?;
    }
    Ok((result, bounded))
}

fn append(
    ctx: &dyn Calls,
    draft: Handle,
    positions: &[u64],
    result: &mut Vec<(u64, u8)>,
) -> Result<(), Error> {
    let from = *positions.first().ok_or(Error::Invalid)?;
    let to = positions.last().ok_or(Error::Invalid)? + 1;
    let len = u32::try_from(to - from).map_err(|_| Error::NoSpace)?;
    // Nearby captured positions share a read; intervening bytes aren't scanned.
    let bytes = ops::read(ctx, draft, from, len)?;
    for &at in positions {
        let index = usize::try_from(at - from).map_err(|_| Error::Invalid)?;
        let byte = *bytes.get(index).ok_or(Error::Stale)?;
        if b"()[]{}<>".contains(&byte) {
            result.push((at, byte));
        }
    }
    Ok(())
}

fn refused(ctx: &dyn Calls, error: Error) -> Result<(), Error> {
    let level = if error == Error::NoSpace { 4 } else { 7 };
    report(ctx, level, &alloc::format!("{error:?}"))
}

fn report(ctx: &dyn Calls, level: u8, message: &str) -> Result<(), Error> {
    let log = cell::resolve(ctx, ROOT, "/sys/log")?;
    let message = alloc::format!("<{level}>rainbow: {message}");
    ops::put(ctx, log, message.into_bytes()).map(|_| ())
}

#[cfg(test)]
mod tests;
