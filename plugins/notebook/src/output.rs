use alloc::vec::Vec;

use reovim_client_api::looks;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::sgr;

use crate::{Notebook, Stored, source::Source};

impl looks::Api for Notebook {
    fn signs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Sign>, Error> {
        Err(Error::Unsupported)
    }

    fn lines(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        self.refresh_output(ctx, rd)?;
        let served = self.served.borrow();
        let held =
            served.iter().find(|it| it.looks == rd).ok_or(Error::Invalid)?;
        let pending = crate::running::pending(self, held.node);
        let source = held
            .source
            .as_ref()
            .or_else(|| pending.as_ref().map(|(_, s)| s.as_ref()));
        let Some(source) = source else { return Ok(Vec::new()) };
        let mut lines = Vec::new();
        for stored in held.runs.values() {
            append(&mut lines, source, stored, &args);
        }
        running(&mut lines, pending, &args);
        Ok(lines)
    }

    fn runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: looks::Range,
    ) -> Result<looks::Runs, Error> {
        self.refresh_output(ctx, rd)?;
        let served = self.served.borrow();
        let held =
            served.iter().find(|it| it.looks == rd).ok_or(Error::Invalid)?;
        let Some(source) = &held.source else {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        };
        let mut runs = Vec::new();
        for stored in held.runs.values() {
            diagnostics(&mut runs, source, stored, &args);
        }
        Ok(looks::Runs { items: runs, settled: true })
    }
}

impl Notebook {
    pub(crate) fn refresh_output(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let (draft, generation, empty) = {
            let served = self.served.borrow();
            let held = served
                .iter()
                .find(|it| it.looks == rd || it.diagnostics == rd)
                .ok_or(Error::Invalid)?;
            (
                held.draft,
                held.source.as_ref().map(|it| it.generation),
                held.runs.is_empty(),
            )
        };
        if empty {
            return Ok(());
        }
        if generation == Some(crate::source::generation(ctx, draft)?) {
            return Ok(());
        }
        let source = Source::read(ctx, draft)?;
        let mut served = self.served.borrow_mut();
        let held = served
            .iter_mut()
            .find(|it| it.looks == rd || it.diagnostics == rd)
            .ok_or(Error::Invalid)?;
        for stored in held.runs.values_mut() {
            stored.stale = outdated(&source, stored);
            stored.runtime_current &= !stored.stale;
        }
        held.source = Some(source);
        Ok(())
    }
}

fn outdated(source: &Source, stored: &Stored) -> bool {
    let Ok(index) = usize::try_from(stored.run.cell) else { return true };
    let Some(range) = source.cells.get(index) else { return true };
    stale(source, stored, range)
}

fn append(
    lines: &mut Vec<looks::Virtual>,
    source: &Source,
    stored: &Stored,
    args: &looks::Range,
) {
    let run = &stored.run;
    let Ok(index) = usize::try_from(run.cell) else { return };
    let Some(range) = source.cells.get(index) else { return };
    let at = source.text[..range.end]
        .char_indices()
        .next_back()
        .map_or(0, |(at, _)| at) as u64;
    if !(args.from..=args.to).contains(&at) {
        return;
    }
    let outdated = stored.stale;
    for value in &run.result.values {
        let style = meaning(outdated, value.tier);
        rows(
            lines,
            at,
            &alloc::string::String::from_utf8_lossy(&value.output),
            style,
        );
    }
    if run.result.values.is_empty() {
        rows(
            lines,
            at,
            &alloc::string::String::from_utf8_lossy(&run.result.output),
            meaning(outdated, run.result.tier),
        );
    }
    rows(lines, at, &run.result.diagnostics, meaning(outdated, 2));
    rows(lines, at, &run.result.fault, meaning(outdated, 2));
}

fn diagnostics(
    runs: &mut Vec<looks::Look>,
    source: &Source,
    stored: &Stored,
    args: &looks::Range,
) {
    let run = &stored.run;
    // An old diagnostic's byte offsets cannot identify edited source.
    if stored.stale {
        return;
    }
    for span in &run.result.spans {
        let from = run.from.saturating_add(span.from);
        let to = run.from.saturating_add(span.to);
        if from < to
            && to <= run.to
            && usize::try_from(from)
                .is_ok_and(|at| source.text.is_char_boundary(at))
            && usize::try_from(to)
                .is_ok_and(|at| source.text.is_char_boundary(at))
        {
            diagnostic(runs, args, from, to);
        }
    }
}

fn diagnostic(
    runs: &mut Vec<looks::Look>,
    args: &looks::Range,
    from: u64,
    to: u64,
) {
    if from < to && from < args.to && to > args.from && runs.len() < 4096 {
        runs.push(looks::Look {
            until: 0,
            from,
            to,
            style: sgr::RED,
            priority: 100,
        });
    }
}

fn stale(
    source: &Source,
    stored: &Stored,
    range: &core::ops::Range<usize>,
) -> bool {
    range.start as u64 != stored.run.from
        || range.end as u64 != stored.run.to
        || source.text[range.clone()] != stored.text
}

const fn meaning(stale: bool, tier: u8) -> u64 {
    if stale {
        sgr::DIM
    } else if tier == 0 {
        sgr::GREEN
    } else {
        sgr::RED
    }
}

fn rows(lines: &mut Vec<looks::Virtual>, at: u64, text: &str, style: u64) {
    for line in text.lines() {
        if lines.len() == 4096 {
            lines[4095].text = "[output clipped]".into();
            return;
        }
        let text = line
            .chars()
            .map(|c| if c.is_control() && c != '\t' { '\u{fffd}' } else { c })
            .scan(0, |bytes, c| {
                *bytes += c.len_utf8();
                (*bytes <= 4096).then_some(c)
            })
            .collect();
        lines.push(looks::Virtual {
            column: 0,
            until: 0,
            placement: looks::Virtual::BELOW,
            at,
            priority: 0,
            text,
            style,
        });
    }
}

#[cfg(test)]
mod tests;

fn running(
    lines: &mut Vec<looks::Virtual>,
    pending: Option<(usize, alloc::rc::Rc<Source>)>,
    args: &looks::Range,
) {
    let Some((cell, source)) = pending else { return };
    let Some(range) = source.cells.get(cell) else { return };
    let at = source.text[..range.end]
        .char_indices()
        .next_back()
        .map_or(0, |(at, _)| at) as u64;
    if (args.from..=args.to).contains(&at) {
        rows(lines, at, "[running]", sgr::DIM);
    }
}
