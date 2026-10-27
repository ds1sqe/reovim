use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use reovim_client_api::{exec, looks, notebook};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, encode, ops, sgr, walk::ROOT};

use super::{Binding, PROMPT, Repl, Span};
use crate::{Editor, Key, Mode, count};

impl Editor {
    pub(in crate::repl) fn repl_submit(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        self.sync(ctx)?;
        let vim = self.vim.borrow();
        let mut held = self.repl.borrow_mut();
        let repl = held.as_mut().ok_or(Error::Closed)?;
        let range = repl.range(vim.text());
        let source = String::from(&vim.text()[range.clone()]);
        repl.history.put(0, &source);
        let _ = repl.history.key(Key::Enter);
        let binding = repl.binding.clone();
        let label = repl.name.clone();
        drop(held);
        drop(vim);
        let result = if source.trim().is_empty() {
            empty()
        } else {
            evaluate(ctx, &binding, &label, &source)
                .unwrap_or_else(|error| fault(&failure(error)))
        };
        self.repl_complete(ctx, range, &source, &result)
    }

    fn repl_complete(
        &self,
        ctx: &dyn Calls,
        source_range: Range<usize>,
        source: &str,
        result: &exec::LineResult,
    ) -> Result<(), Error> {
        let notice = format!("{}{}", result.diagnostics, result.fault);
        let level = if result.tier == 0 { 4 } else { 3 };
        self.messages.borrow().push(ctx, level, &notice)?;
        let mut output = String::from("\n");
        let mut spans = Vec::new();
        let from = source_range.end;
        append_result(&mut output, &mut spans, from, result);
        let prompt = from + output.len();
        output.push_str(PROMPT);
        let entry = from + output.len();
        spans.push(Span {
            range: prompt..entry,
            style: sgr::DIM,
            diagnostic: false,
        });
        let end = self.vim.borrow().text().len();
        self.repl_replace(ctx, from..end, output)?;
        let mut held = self.repl.borrow_mut();
        let repl = held.as_mut().ok_or(Error::Closed)?;
        repl.entry = entry;
        repl.edited = false;
        repl.spans.extend(spans);
        diagnostic_spans(repl, source_range, source, result);
        let looks = repl.looks;
        drop(held);
        self.repl_cursor(Mode::Insert);
        if let Some(looks) = looks {
            ctx.changed(looks, reovim_kernel_interface::Kind::Modify)?;
        }
        Ok(())
    }

    pub(crate) fn repl_restart(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Result<String, String>, Error> {
        let binding =
            self.repl.borrow().as_ref().ok_or(Error::Closed)?.binding.clone();
        let result = restart(ctx, &binding);
        let (text, style) = match result {
            Ok(()) => ("[session restarted]\n".into(), sgr::DIM),
            Err(error) => (format!("{}\n", failure(error)), sgr::RED),
        };
        let level = if style == sgr::RED { 3 } else { 6 };
        self.messages.borrow().push(ctx, level, &text)?;
        let range = {
            let vim = self.vim.borrow();
            self.repl.borrow().as_ref().ok_or(Error::Closed)?.range(vim.text())
        };
        let mut output = String::from("\n");
        output.push_str(&text);
        let prompt = range.end + output.len();
        output.push_str(PROMPT);
        let entry = range.end + output.len();
        let end = self.vim.borrow().text().len();
        self.repl_replace(ctx, range.end..end, output)?;
        let mut held = self.repl.borrow_mut();
        let repl = held.as_mut().ok_or(Error::Closed)?;
        repl.spans.push(Span {
            range: range.end + 1..prompt,
            style,
            diagnostic: false,
        });
        repl.spans.push(Span {
            range: prompt..entry,
            style: sgr::DIM,
            diagnostic: false,
        });
        repl.entry = entry;
        repl.edited = true;
        drop(held);
        self.repl_cursor(Mode::Normal);
        Ok(result.map(|()| String::new()).map_err(failure))
    }
}

impl looks::Api for Editor {
    fn signs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Sign>, Error> {
        Err(Error::Unsupported)
    }

    fn runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: looks::Range,
    ) -> Result<looks::Runs, Error> {
        if let Some(items) = self.flash_runs(ctx, rd, &args)? {
            return Ok(looks::Runs { items, settled: true });
        }
        let held = self.repl.borrow();
        let repl = held
            .as_ref()
            .filter(|it| it.looks == Some(rd))
            .ok_or(Error::Gone)?;
        let vim = self.vim.borrow();
        let mut items: Vec<_> = repl
            .spans
            .iter()
            .filter(|span| {
                span.range.start < count(args.to)
                    && span.range.end > count(args.from)
                    && vim.text().is_char_boundary(span.range.start)
                    && vim.text().is_char_boundary(span.range.end)
            })
            .take(4096)
            .map(|span| looks::Look {
                until: 0,
                from: span.range.start as u64,
                to: span.range.end as u64,
                style: span.style,
                priority: if span.diagnostic { 100 } else { 10 },
            })
            .collect();
        items.extend(self.flash_items(ctx, repl.draft, &args)?);
        Ok(looks::Runs { items, settled: true })
    }

    fn lines(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        if self.ordinary_looks(rd) {
            return Ok(Vec::new());
        }
        let held = self.repl.borrow();
        if held.as_ref().is_none_or(|it| it.looks != Some(rd)) {
            return Err(Error::Gone);
        }
        Ok(Vec::new())
    }
}

pub(super) fn live(ctx: &dyn Calls, binding: &Binding) -> Result<(), Error> {
    let actual = match cell::resolve(ctx, ROOT, &binding.path) {
        Ok(rd) => rd,
        Err(
            Error::Invalid | Error::Gone | Error::Unsupported | Error::Closed,
        ) => return Err(Error::Closed),
        Err(error) => return Err(error),
    };
    if actual != binding.rd {
        return Err(Error::Closed);
    }
    Ok(())
}

fn evaluate(
    ctx: &dyn Calls,
    binding: &Binding,
    label: &str,
    source: &str,
) -> Result<exec::LineResult, Error> {
    live(ctx, binding)?;
    let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let reply: Rd = decode(&ops::call(
        ctx,
        service,
        exec::hash(),
        &exec::decl().methods[2],
        encode(&exec::Line {
            surface: binding.path.clone(),
            label: label.into(),
            text: source.into(),
        }),
    )?)?;
    let result: exec::LineResult = decode(&ops::bytes(ctx, reply)?)?;
    if result.stream != ROOT {
        reovim_sdk::cell::Open::stream(ctx, result.stream)?.close(ctx)?;
    }
    Ok(result)
}

fn restart(ctx: &dyn Calls, binding: &Binding) -> Result<(), Error> {
    live(ctx, binding)?;
    if binding.shared {
        let number = ops::info(ctx, binding.rd)?.name.ok_or(Error::Invalid)?;
        let node =
            cell::resolve(ctx, ROOT, &format!("/self/notebook/{number}"))?;
        ops::call(
            ctx,
            node,
            notebook::hash(),
            &notebook::decl().methods[4],
            encode(&()),
        )?;
    } else {
        let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        ops::call(
            ctx,
            service,
            exec::hash(),
            &exec::decl().methods[4],
            encode(&binding.path),
        )?;
    }
    Ok(())
}

const fn empty() -> exec::LineResult {
    exec::LineResult {
        runtime: Vec::new(),
        spans: Vec::new(),
        values: Vec::new(),
        output: Vec::new(),
        diagnostics: String::new(),
        fault: String::new(),
        tier: 0,
        stream: ROOT,
    }
}

fn fault(text: &str) -> exec::LineResult {
    exec::LineResult { fault: format!("{text}\n"), tier: 2, ..empty() }
}

fn failure(error: Error) -> String {
    if error == Error::Closed {
        "REPL: bound session is closed".into()
    } else {
        format!("REPL: {error:?}")
    }
}

fn append_result(
    text: &mut String,
    spans: &mut Vec<Span>,
    at: usize,
    result: &exec::LineResult,
) {
    let mut rows = 0;
    if result.values.is_empty() {
        rows_of(
            text,
            spans,
            at,
            &String::from_utf8_lossy(&result.output),
            result.tier,
            &mut rows,
        );
    } else {
        for value in &result.values {
            rows_of(
                text,
                spans,
                at,
                &String::from_utf8_lossy(&value.output),
                value.tier,
                &mut rows,
            );
        }
    }
    rows_of(text, spans, at, &result.diagnostics, 2, &mut rows);
    rows_of(text, spans, at, &result.fault, 2, &mut rows);
}

fn rows_of(
    text: &mut String,
    spans: &mut Vec<Span>,
    at: usize,
    value: &str,
    tier: u8,
    rows: &mut usize,
) {
    if *rows > 4096 {
        return;
    }
    let clean =
        String::from_utf8_lossy(&sgr::plain(value.as_bytes())).into_owned();
    for line in clean.lines() {
        if *rows >= 4096 {
            clipped_rows(text, spans, at);
            *rows = 4097;
            return;
        }
        let from = at + text.len();
        let clipped: String = line
            .chars()
            .map(|c| if c.is_control() && c != '\t' { '\u{fffd}' } else { c })
            .scan(0, |bytes, c| {
                *bytes += c.len_utf8();
                (*bytes <= 4096).then_some(c)
            })
            .collect();
        text.push_str(&clipped);
        text.push('\n');
        spans.push(Span {
            range: from..at + text.len(),
            style: if tier == 0 { sgr::GREEN } else { sgr::RED },
            diagnostic: false,
        });
        *rows += 1;
    }
}

fn clipped_rows(text: &mut String, spans: &mut [Span], at: usize) {
    let Some(last) = spans.last_mut() else { return };
    text.truncate(last.range.start - at);
    text.push_str("[output clipped]\n");
    last.range.end = at + text.len();
}

fn diagnostic_spans(
    repl: &mut Repl,
    range: Range<usize>,
    source: &str,
    result: &exec::LineResult,
) {
    for span in &result.spans {
        let (from, to) = (count(span.from), count(span.to));
        if from < to
            && source.is_char_boundary(from)
            && source.is_char_boundary(to)
        {
            repl.spans.push(Span {
                range: range.start + from..range.start + to,
                style: sgr::RED,
                diagnostic: true,
            });
        }
    }
    if !result.fault.is_empty() && !range.is_empty() {
        repl.spans.push(Span { range, style: sgr::RED, diagnostic: true });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_plain_bounded_utf8_with_visible_clipping() {
        let mut text = String::new();
        let mut spans = Vec::new();
        let mut rows = 0;
        rows_of(
            &mut text,
            &mut spans,
            0,
            "\x1b[31mλ\x1b[0m\x07\t",
            0,
            &mut rows,
        );
        assert_eq!(text, "λ\u{fffd}\t\n");
        rows_of(&mut text, &mut spans, 0, &"λ".repeat(3000), 0, &mut rows);
        assert_eq!(text.lines().nth(1).unwrap(), "λ".repeat(2048));
        rows_of(&mut text, &mut spans, 0, &"row\n".repeat(4096), 0, &mut rows);
        assert!(text.ends_with("[output clipped]\n"));
        let clipped = text.clone();
        rows_of(&mut text, &mut spans, 0, "fault", 2, &mut rows);
        assert_eq!(text, clipped);
        assert!(spans.iter().all(|span| {
            text.is_char_boundary(span.range.start)
                && text.is_char_boundary(span.range.end)
        }));
    }
}
