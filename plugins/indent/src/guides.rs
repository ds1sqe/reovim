//! Bounded whitespace interpretation; Language supplies advice, not depth.

use alloc::vec::Vec;
use reovim_client_api::{draft, looks, windows::windows::Facts};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{ops, sgr};
use reovim_syntax_api::view;

const BYTES: u64 = 64 * 1024;
const GUIDES: usize = 256;
const DEPTH: u64 = 32;

#[derive(Clone)]
pub struct Presentation {
    pub facts: Facts,
    pub items: Vec<looks::Virtual>,
    pub settled: bool,
    pub fault: Option<Error>,
}

struct Line {
    at: u64,
    number: u64,
    columns: u64,
    blank: bool,
}

pub fn present(ctx: &dyn Calls, facts: Facts) -> Presentation {
    render(ctx, facts.clone()).unwrap_or_else(|fault| Presentation {
        facts,
        items: Vec::new(),
        settled: !matches!(fault, Error::Busy | Error::Stale),
        fault: Some(fault),
    })
}

fn render(ctx: &dyn Calls, facts: Facts) -> Result<Presentation, Error> {
    let mut result =
        Presentation { facts, items: Vec::new(), settled: true, fault: None };
    if !result.facts.indentguides {
        return Ok(result);
    }
    if !(1..=256).contains(&result.facts.tabstop)
        || result.facts.shiftwidth > 256
    {
        return Err(Error::Invalid);
    }
    let lines = source(ctx, &result.facts)?;
    let width = match result.facts.shiftwidth {
        0 => result.facts.tabstop,
        width => width,
    };
    let mut advices = 0;
    for (index, line) in lines.iter().enumerate() {
        let columns =
            columns(ctx, &mut result, &lines, index, width, &mut advices)?;
        append(&mut result.items, line.at, columns, width)?;
    }
    Ok(result)
}

fn source(ctx: &dyn Calls, facts: &Facts) -> Result<Vec<Line>, Error> {
    let size = facts.segments.iter().try_fold(0_u64, |sum, segment| {
        let bytes =
            segment.to.checked_sub(segment.from).ok_or(Error::Invalid)?;
        sum.checked_add(bytes).filter(|sum| *sum <= BYTES).ok_or(Error::NoSpace)
    })?;
    let _ = size;
    let h = ctx.open(facts.over, Rights::READ)?;
    let result = read_lines(ctx, h, facts);
    ops::close(ctx, h)?;
    result
}

fn read_lines(
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    facts: &Facts,
) -> Result<Vec<Line>, Error> {
    if draft::Call(&mut &*ctx, h).generation()? != facts.generation {
        return Err(Error::Stale);
    }
    let mut lines = Vec::new();
    for segment in &facts.segments {
        let len = u32::try_from(segment.to - segment.from)
            .map_err(|_| Error::NoSpace)?;
        let bytes = ops::read(ctx, h, segment.from, len)?;
        if bytes.len() != len as usize {
            return Err(Error::Stale);
        }
        let text = core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
        let (columns, blank) = indentation(text, facts.tabstop);
        lines.push(Line {
            at: segment.from,
            number: segment.line,
            columns,
            blank,
        });
    }
    if draft::Call(&mut &*ctx, h).generation()? != facts.generation {
        return Err(Error::Stale);
    }
    Ok(lines)
}

fn indentation(text: &str, tabstop: u64) -> (u64, bool) {
    let mut columns = 0;
    for c in text.chars() {
        match c {
            ' ' => columns += 1,
            '\t' => columns += tabstop - columns % tabstop,
            '\n' | '\r' => return (columns, true),
            _ => return (columns, false),
        }
    }
    (columns, true)
}

fn columns(
    ctx: &dyn Calls,
    result: &mut Presentation,
    lines: &[Line],
    index: usize,
    width: u64,
    advices: &mut u8,
) -> Result<u64, Error> {
    let line = &lines[index];
    if !line.blank {
        return Ok(line.columns);
    }
    let before = lines[..index].iter().rev().find(|line| !line.blank);
    let after = lines[index + 1..].iter().find(|line| !line.blank);
    let surrounding = before
        .into_iter()
        .chain(after)
        .map(|line| line.columns)
        .max()
        .unwrap_or(line.columns);
    let ambiguous = before.map(|v| v.columns) != after.map(|v| v.columns);
    if !ambiguous || *advices == 2 {
        return Ok(surrounding);
    }
    *advices += 1;
    match advice(ctx, &result.facts, line.number, width) {
        Ok(Some(columns)) => Ok(columns),
        Ok(None) | Err(Error::Unsupported | Error::Invalid) => Ok(surrounding),
        Err(Error::Busy) => {
            result.settled = false;
            Ok(0)
        }
        Err(error) => Err(error),
    }
}

fn advice(
    ctx: &dyn Calls,
    facts: &Facts,
    line: u64,
    width: u64,
) -> Result<Option<u64>, Error> {
    let syntax = ops::lookup(ctx, facts.over, "syntax")?;
    let h = ctx.open(syntax, Rights::READ)?;
    let answer = view::Call(&mut &*ctx, h).indent(view::IndentAt {
        line,
        width: u32::try_from(width).map_err(|_| Error::Invalid)?,
        tabstop: u32::try_from(facts.tabstop).map_err(|_| Error::Invalid)?,
    });
    ops::close(ctx, h)?;
    let answer = answer?;
    let draft = ctx.open(facts.over, Rights::READ)?;
    let generation = draft::Call(&mut &*ctx, draft).generation();
    ops::close(ctx, draft)?;
    if generation? != facts.generation {
        return Err(Error::Stale);
    }
    Ok(u64::try_from(answer.columns).ok())
}

fn append(
    items: &mut Vec<looks::Virtual>,
    at: u64,
    columns: u64,
    width: u64,
) -> Result<(), Error> {
    let depth = columns / width;
    if depth > DEPTH
        || items.len() + usize::try_from(depth).map_err(|_| Error::NoSpace)?
            > GUIDES
    {
        return Err(Error::NoSpace);
    }
    for level in 0..depth {
        items.push(looks::Virtual {
            at,
            placement: looks::Virtual::OVERLAY,
            column: level * width,
            priority: 1,
            text: "│".into(),
            style: sgr::WHITESPACE,
            until: 0,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
