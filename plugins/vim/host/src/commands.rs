//! Typed command providers reuse the editor's validated effect paths.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd, Ty};
use reovim_plugin_vim::bins::{GROUP, canonical};
use reovim_sdk::dynamic::{self, Value};
use reovim_sdk::{cell, decode, env, ops, walk::ROOT};

use crate::{E481, E492, Editor, bins, named};

const E319: &str = "E319: Sorry, the command is not available in this version";

// Reject unsupported Ex syntax before it can be interpreted as Fipe.
fn command_parts(
    line: &str,
    script: bool,
) -> Result<(&str, &str, bool, &str), &'static str> {
    let (range, name, bang, tail) = reovim_plugin_vim::ex_parts(line);
    // A script can use Fipe negation or inequality outside Ex commands.
    if !script && name.is_empty() && bang {
        return Err(E319);
    }
    let name = canonical(name);
    if !tail.is_empty()
        && matches!(
            name,
            "quit"
                | "qall"
                | "cquit"
                | "wqall"
                | "xall"
                | "only"
                | "close"
                | "hide"
        )
    {
        return Err("E488: Trailing characters");
    }
    Ok((range, name, bang, tail))
}

pub fn dispatch(
    editor: &Editor,
    ctx: &dyn Calls,
    rd: Rd,
    input: &[u8],
) -> Result<Vec<u8>, Error> {
    let name = named(ctx, rd)?;
    let name = canonical(&name);
    let declaration =
        editor.commands.declaration(name).ok_or(Error::Unsupported)?;
    let method = &declaration.methods[0];
    let request = dynamic::decode(&method.input, input)?;
    let Some(Value::Utf8(surface)) = request.field("surface") else {
        return Err(Error::Invalid);
    };
    let home = cell::resolve(ctx, ROOT, surface)?;
    let range = env::get(ctx, home, "range")?.unwrap_or_default();
    let bang = match env::get(ctx, home, "bang")?.as_deref() {
        None | Some("" | "false" | "False") => false,
        Some("true" | "True") => true,
        _ => return Err(Error::Invalid),
    };
    let args = request.field("args").ok_or(Error::Invalid)?;
    if editor.file_running.get() {
        editor.refresh_shell(ctx)?;
    }
    let result = execute(editor, ctx, rd, name, (&range, bang), args)?;
    if name == "messages" && result.is_ok() {
        editor.listing.set(Some(editor.vim.borrow().notice().0));
    }
    if editor.file_running.get() && editor.stay()?.asked.get() {
        editor.file_left.set(true);
        return Err(Error::Closed);
    }
    answer(&method.output, result.map(Value::Utf8))
}

fn execute(
    editor: &Editor,
    ctx: &dyn Calls,
    rd: Rd,
    name: &str,
    (range, bang): (&str, bool),
    args: &Value,
) -> Result<Result<String, String>, Error> {
    editor.vim.borrow_mut().rung();
    let input_type = bins::arguments(name);
    let Ty::Record(_, fields) = &input_type else {
        return Err(Error::Invalid);
    };
    if !range.is_empty() && !fields.iter().any(|f| f.name == "address") {
        editor.fails(E481);
        return Ok(Err(E481.into()));
    }
    if bang && !fields.iter().any(|f| f.name == "bang") {
        editor.fails("E477: No ! allowed");
        return Ok(Err("E477: No ! allowed".into()));
    }
    if matches!(
        name,
        "FipeRun" | "FipeRunNext" | "FipeRunAll" | "FipeRestart" | "FipeRepl"
    ) {
        return editor.notebook(ctx, name);
    }
    if matches!(
        name,
        "GitNextHunk"
            | "GitPreviousHunk"
            | "GitStageHunk"
            | "GitResetHunk"
            | "GitPreviewHunk"
            | "GitBlameLine"
            | "GitBranches"
            | "GitLog"
    ) {
        let count = match args.field("count") {
            Some(Value::U64(count)) => *count,
            None => 1,
            _ => return Err(Error::Invalid),
        };
        return Ok(editor.git(ctx, name, count));
    }
    if matches!(name, "DiagnosticNext" | "DiagnosticPrevious") {
        return editor.diagnostic(ctx, name == "DiagnosticPrevious");
    }
    if matches!(name, "global" | "vglobal") {
        return global(editor, ctx, range, args, bang || name == "vglobal");
    }
    let values = fields
        .iter()
        .map(|field| {
            let value = match field.name.as_str() {
                "address" => Value::Utf8(range.into()),
                "bang" => Value::Bool(bang),
                name => args.field(name).cloned().ok_or(Error::Invalid)?,
            };
            Ok((field.name.clone(), value))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let input = dynamic::encode(&input_type, &Value::Record(values))?;
    let text = match bins::dispatch(editor, ctx, rd, &input) {
        Ok(text) => text,
        Err(error) => {
            editor.failed_effect(ctx, name, error)?;
            return Ok(Err(editor.message()));
        }
    };
    let failed = editor.vim.borrow_mut().rung();
    if failed {
        editor.fails_with(&text);
    } else {
        editor.says(&text);
    }
    Ok(if failed { Err(text) } else { Ok(text) })
}

fn global(
    editor: &Editor,
    ctx: &dyn Calls,
    range: &str,
    args: &Value,
    invert: bool,
) -> Result<Result<String, String>, Error> {
    let Some(Value::Utf8(spec)) = args.field("spec") else {
        return Err(Error::Invalid);
    };
    let picked = {
        let mut vim = editor.vim.borrow_mut();
        vim.say(String::new());
        let range = if range.is_empty() {
            (0, vim.line_count() - 1)
        } else {
            match vim.lines_of(range) {
                Ok(range) => range,
                Err(_) => return Ok(Err(vim.saying())),
            }
        };
        vim.picking(range, spec, invert)
    };
    let sliced = editor.slices.asked.take();
    if picked && editor.work(ctx, sliced) && editor.vim.borrow_mut().chosen() {
        editor.global_lines(ctx, sliced)?;
    }
    let vim = editor.vim.borrow();
    let failed = vim.ringing();
    let message = vim.said().into();
    Ok(if failed { Err(message) } else { Ok(message) })
}

fn answer(ty: &Ty, result: Result<Value, String>) -> Result<Vec<u8>, Error> {
    let Ty::Choice(_, variants) = ty else { return Err(Error::Invalid) };
    let (name, value) = match result {
        Ok(_) if variants[0].ty == Ty::Unit => ("Ok", Value::Unit),
        Ok(value) => ("Ok", value),
        Err(text) => ("Err", Value::Utf8(text)),
    };
    dynamic::encode(ty, &Value::Choice(name.into(), Box::new(value)))
}

impl Editor {
    /// Prepare and execute an Ex command through the declared line service.
    /// Range and bang are surface env keys; the final String is quoted whole.
    ///
    /// ```ignore
    /// editor.line(ctx, "2,3delete")?;
    /// ```
    ///
    /// # Errors
    /// Tree, executor and output-cell failures propagate. The next frame
    /// displays multi-line output in a read-only window.
    pub fn line(&self, ctx: &dyn Calls, line: &str) -> Result<(), Error> {
        self.run_line(ctx, line, false)
    }

    pub(super) fn run_line(
        &self,
        ctx: &dyn Calls,
        line: &str,
        bound: bool,
    ) -> Result<(), Error> {
        let name = canonical(reovim_plugin_vim::ex_parts(line).1);
        if !super::commanded::needs_server(name, bound) {
            return self.run_command(ctx, line, bound);
        }
        self.commanded(|| self.run_command(ctx, line, bound))?;
        let said = self.message();
        let busy = said == super::window_commands::E565
            || said.trim_end().ends_with(": Busy");
        if busy && self.unanswered(ctx) {
            self.fails(&alloc::format!(":{line}: {}", super::saves::SILENT));
        }
        Ok(())
    }

    fn run_command(
        &self,
        ctx: &dyn Calls,
        line: &str,
        bound: bool,
    ) -> Result<(), Error> {
        use reovim_client_api::exec;
        use reovim_kernel_interface::Rights;
        self.keep_line(line, bound);
        let (range, name, bang, tail) = match command_parts(line, false) {
            Ok(parts) => parts,
            Err(error) => {
                return self.command_output(
                    ctx,
                    line,
                    error.into(),
                    bound,
                    true,
                );
            }
        };
        if name == "source" && range.is_empty() && !bang {
            return self.sourced(ctx, tail, line, bound);
        }
        let own = self.commands.declaration(name).is_some();
        let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        let mut caller = ctx;
        self.env.put(env::Set { key: "range".into(), value: range.into() });
        self.env.put(env::Set {
            key: "bang".into(),
            value: if bang { "true" } else { "false" }.into(),
        });
        let text = if own {
            cut(name, tail)
        } else if !range.is_empty() || bang {
            Ok(alloc::format!("{name} {tail}"))
        } else {
            Ok(line.into())
        };
        let text = match text {
            Ok(text) => text,
            Err(error) => {
                return self.command_output(
                    ctx,
                    line,
                    error.into(),
                    bound,
                    true,
                );
            }
        };
        let h = ctx.open(service, Rights::WRITE)?;
        let old = (name == "bdelete")
            .then(|| self.delete_command.replace(Some(String::from(line))));
        let output = exec::Call(&mut caller, h).line(exec::Line {
            label: String::new(),
            surface: "/self/vim".into(),
            text,
        });
        if let Some(old) = old {
            self.delete_command.replace(old);
        }
        ops::close(ctx, h)?;
        let mut result: exec::LineResult = decode(&ops::bytes(ctx, output?)?)?;
        finish_output(ctx, &mut result, true)?;
        let failed = result.tier != 0;
        // What a `:g` has to say stays with it until its last line is done.
        let paused = self.vim.borrow().marking() && self.vim.borrow().working();
        if paused && !failed {
            return self.refresh_shell(ctx);
        }
        let text =
            if result.diagnostics.starts_with("/self/vim:1:1: unknown name") {
                alloc::format!("{E492} {line}")
            } else if name == "load"
                && result.tier == 2
                && result.fault.trim_end().ends_with("host: client.load: Busy")
            {
                "module is still in use; :load again shortly".into()
            } else if result.tier == 2 {
                alloc::format!("{}{}", result.diagnostics, result.fault)
            } else if !failed && own && name != "point" {
                self.vim.borrow_mut().saying()
            } else {
                String::from_utf8_lossy(&result.output).into_owned()
            };
        self.command_output(ctx, line, text, bound, failed)?;
        self.refresh_shell(ctx)?;
        Ok(())
    }

    pub(super) fn unit(
        &self,
        ctx: &dyn Calls,
        label: &str,
        text: &str,
        read_output: bool,
    ) -> Result<reovim_client_api::exec::LineResult, Error> {
        use reovim_client_api::exec;
        use reovim_kernel_interface::Rights;
        self.env.put(env::Set { key: "range".into(), value: String::new() });
        self.env.put(env::Set { key: "bang".into(), value: "false".into() });
        let prepared = match prepare(&self.commands, text) {
            Ok(prepared) => prepared,
            Err((line, error)) => {
                return Ok(exec::LineResult {
                    runtime: Vec::new(),
                    spans: Vec::new(),
                    values: Vec::new(),
                    output: Vec::new(),
                    diagnostics: alloc::format!("{label}:{line}:1: {error}"),
                    fault: String::new(),
                    tier: 2,
                    stream: crate::NONE,
                });
            }
        };
        let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        let h = ctx.open(service, Rights::WRITE)?;
        self.file_left.set(false);
        self.file_running.set(true);
        let mut caller = ctx;
        let result = exec::Call(&mut caller, h).line(exec::Line {
            surface: "/self/vim".into(),
            label: label.into(),
            text: prepared,
        });
        self.file_running.set(false);
        ops::close(ctx, h)?;
        let mut result: exec::LineResult = decode(&ops::bytes(ctx, result?)?)?;
        finish_output(ctx, &mut result, read_output)?;
        result.diagnostics = ex_diagnostics(label, text, &result.diagnostics);
        self.refresh_shell(ctx)?;
        Ok(result)
    }

    fn refresh_shell(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut shell = self.shell.borrow().clone();
        shell.refresh(ctx)?;
        self.rebased(ctx, shell.cwd())?;
        self.refresh_names(ctx);
        *self.shell.borrow_mut() = shell;
        Ok(())
    }

    fn sourced(
        &self,
        ctx: &dyn Calls,
        path: &str,
        line: &str,
        bound: bool,
    ) -> Result<(), Error> {
        let Ok((label, text)) = self.source_text(ctx, path) else {
            self.fails(&alloc::format!("E484: Can't open file {path}"));
            self.clear_inputs(ctx)?;
            return Ok(());
        };
        let result = self.unit(ctx, &label, &text, true)?;
        let failed = result.tier != 0;
        let text = if failed {
            let failures = failure_text(&label, &result.values);
            alloc::format!("{}{}{}", result.diagnostics, failures, result.fault)
        } else {
            String::from_utf8_lossy(&result.output).into_owned()
        };
        self.command_output(ctx, line, text, bound, failed)
    }

    fn source_text(
        &self,
        ctx: &dyn Calls,
        path: &str,
    ) -> Result<(String, String), Error> {
        let target = self.at(ctx, path).ok_or(Error::Gone)?;
        let label = ops::where_is(ctx, target)?;
        let text = String::from_utf8(ops::bytes(ctx, target)?)
            .map_err(|_| Error::Invalid)?;
        Ok((label, text))
    }

    pub(super) fn ex_command(
        &self,
        ctx: &dyn Calls,
        line: &str,
    ) -> Result<(), Error> {
        let (range, name, bang, tail) = match command_parts(line, false) {
            Ok(parts) => parts,
            Err(error) => {
                self.fails(error);
                return Ok(());
            }
        };
        if self.commands.declaration(name).is_none() {
            self.fails(&alloc::format!("{E492} {line}"));
            return Ok(());
        }
        let args = match ex_args(name, tail) {
            Ok(args) => args,
            Err(message) => {
                self.fails(message);
                return Ok(());
            }
        };
        let rd = ops::lookup(ctx, self.command_bin()?, name)?;
        let _ = execute(self, ctx, rd, name, (range, bang), &args)?;
        Ok(())
    }
}

fn finish_output(
    ctx: &dyn Calls,
    result: &mut reovim_client_api::exec::LineResult,
    read: bool,
) -> Result<(), Error> {
    if result.stream != ROOT {
        let mut stream = cell::Open::stream(ctx, result.stream)?;
        if read {
            result.output.extend(stream.more(ctx)?.0);
        }
        stream.close(ctx)?;
    }
    result.output = reovim_sdk::sgr::plain(&result.output);
    Ok(())
}

fn cut(name: &str, tail: &str) -> Result<String, &'static str> {
    if name == "bind" {
        let (keys, command, doc, conditions) = binding_args(tail)?;
        let mut line = String::from("bind ");
        quote(&mut line, keys);
        line.push(' ');
        quote(&mut line, &command);
        line.push(' ');
        quote(&mut line, &doc);
        line.push(' ');
        quote(&mut line, &conditions);
        return Ok(line);
    }
    let mut line = String::from(name);
    let (prefix, tail) = match name {
        "search" => search_flag(tail),
        "point" => return Ok(alloc::format!("{name} {tail}")),
        _ if !tail.is_empty() => ("", tail),
        _ => return Ok(line),
    };
    if !prefix.is_empty() {
        line.push(' ');
        line.push_str(prefix);
    }
    line.push(' ');
    quote(&mut line, tail);
    Ok(line)
}

fn search_flag(tail: &str) -> (&str, &str) {
    let at = tail.find(char::is_whitespace).unwrap_or(tail.len());
    let first = &tail[..at];
    if matches!(first, "--backward" | "-backward" | "-b") {
        (first, tail[at..].trim_start())
    } else {
        ("", tail)
    }
}

fn quote(line: &mut String, text: &str) {
    use core::fmt::Write;
    line.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => line.push_str("\\\\"),
            '"' => line.push_str("\\\""),
            '\n' => line.push_str("\\n"),
            '\r' => line.push_str("\\r"),
            '\t' => line.push_str("\\t"),
            // A pasted line may have any; the parser takes none as it is.
            ch if ch.is_ascii_control() => {
                let _ = write!(line, "\\x{:02x}", u32::from(ch));
            }
            ch => line.push(ch),
        }
    }
    line.push('"');
}

/// Ex owns the inner command's words, including its final String.
fn ex_args(name: &str, tail: &str) -> Result<Value, &'static str> {
    if name == "bind" {
        let (keys, line, doc, conditions) = binding_args(tail)?;
        return Ok(Value::Record(alloc::vec![
            ("keys".into(), Value::Utf8(keys.into())),
            ("line".into(), Value::Utf8(line)),
            ("doc".into(), Value::Utf8(doc)),
            ("conditions".into(), Value::Utf8(conditions)),
        ]));
    }
    let input = bins::arguments(name);
    let Ty::Record(_, fields) = input else {
        return Err("E474: Invalid argument");
    };
    let (prefix, tail) = match name {
        "search" => search_flag(tail),
        "point" => (tail, ""),
        _ => ("", tail),
    };
    if matches!(name, "point") && !point_flags(prefix) {
        return Err("E474: Invalid argument");
    }
    let mut values = Vec::new();
    for field in
        fields.iter().filter(|f| !matches!(f.name.as_str(), "address" | "bang"))
    {
        let value = match field.name.as_str() {
            "backward" => Value::Bool(!prefix.is_empty()),
            "col" => Value::Bool(flagged(prefix, "--col", 'c')),
            "relative" => Value::Bool(flagged(prefix, "--relative", 'r')),
            "yank" => Value::Bool(flagged(prefix, "--yank", 'y')),
            "text" if name == "point" => {
                Value::Bool(flagged(prefix, "--text", 't'))
            }
            "host" => Value::Bool(flagged(prefix, "--host", 'h')),
            _ => Value::Utf8(tail.into()),
        };
        values.push((field.name.clone(), value));
    }
    if values.is_empty() && !tail.is_empty() {
        return Err("E488: Trailing characters");
    }
    Ok(Value::Record(values))
}

fn short_point_flags(flag: &str) -> Option<&str> {
    flag.strip_prefix('-').filter(|word| {
        !word.is_empty() && word.chars().all(|c| "cryth".contains(c))
    })
}

fn point_flags(flags: &str) -> bool {
    flags.split_whitespace().all(|flag| {
        let long = flag.strip_prefix("--").or_else(|| flag.strip_prefix('-'));
        matches!(long, Some("col" | "relative" | "yank" | "text" | "host"))
            || short_point_flags(flag).is_some()
    })
}

fn flagged(flags: &str, long: &str, short: char) -> bool {
    flags.split_whitespace().any(|flag| {
        flag == long
            || flag.strip_prefix('-') == long.strip_prefix("--")
            || short_point_flags(flag).is_some_and(|word| word.contains(short))
    })
}

/// The surface cuts words; the executor checks the resulting unit once.
fn prepare(
    commands: &crate::command_tree::Commands,
    text: &str,
) -> Result<String, (usize, &'static str)> {
    let mut prepared = String::new();
    for (index, line) in text.lines().enumerate() {
        prepare_line(commands, &mut prepared, line)
            .map_err(|e| (index + 1, e))?;
        prepared.push('\n');
    }
    Ok(prepared)
}

fn prepare_line(
    commands: &crate::command_tree::Commands,
    prepared: &mut String,
    line: &str,
) -> Result<(), &'static str> {
    let trimmed = line.trim();
    let (range, name, bang, tail) = command_parts(trimmed, true)?;
    if trimmed.starts_with('#') || commands.declaration(name).is_none() {
        prepared.push_str(line);
        return Ok(());
    }
    prepared.push_str("with range ");
    quote(prepared, range);
    prepared.push_str(" { with bang ");
    prepared.push_str(if bang { "True" } else { "False" });
    prepared.push_str(" { ");
    prepared.push_str(&cut(name, tail)?);
    prepared.push_str(" } }");
    Ok(())
}

fn failure_text(
    label: &str,
    values: &[reovim_client_api::exec::Located],
) -> String {
    use core::fmt::Write as _;
    let mut text = String::new();
    for value in values.iter().filter(|value| value.tier == 1) {
        let _ = write!(
            text,
            "{label}:{}: {}",
            value.line,
            String::from_utf8_lossy(&value.output)
        );
    }
    text
}

fn ex_diagnostics(label: &str, text: &str, diagnostics: &str) -> String {
    use core::fmt::Write as _;
    let mut output = String::new();
    for diagnostic in diagnostics.lines() {
        let message = unknown_command(label, text, diagnostic)
            .unwrap_or_else(|| diagnostic.into());
        let _ = writeln!(output, "{message}");
    }
    output
}

fn unknown_command(
    label: &str,
    text: &str,
    diagnostic: &str,
) -> Option<String> {
    let located = diagnostic.strip_prefix(label)?.strip_prefix(':')?;
    let mut fields = located.splitn(3, ':');
    let line = fields.next()?.parse::<usize>().ok()?;
    let column = fields.next()?.parse::<usize>().ok()?;
    let message = fields.next()?.trim_start();
    if !message.starts_with("unknown name") {
        return None;
    }
    let original = text.lines().nth(line.checked_sub(1)?)?;
    let head = original.chars().take_while(|ch| ch.is_whitespace()).count() + 1;
    if column != head {
        return None;
    }
    Some(alloc::format!("{label}:{line}:{column}: {E492} {}", original.trim()))
}

fn word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, tail)| (word, tail.trim_start()))
}

fn binding_args(
    tail: &str,
) -> Result<(&str, String, String, String), &'static str> {
    let (mut keys, mut tail) = word(tail);
    let mut pairs = Vec::new();
    while keys == "-in" {
        let (pair, rest) = word(tail);
        if pair == GROUP {
            return Err("E474: A group cannot use -in");
        }
        pairs.push(if pair.is_empty() { "=" } else { pair });
        (keys, tail) = word(rest);
    }
    if keys == GROUP {
        let (prefix, rest) = word(tail);
        if !pairs.is_empty() || prefix == "-in" || word(rest).0 == "-in" {
            return Err("E474: A group cannot use -in");
        }
        if prefix.is_empty() || prefix == GROUP || !rest.starts_with('"') {
            return Err("E474: Expected one prefix and a quoted group name");
        }
        if !reovim_plugin_vim::Vim::valid_group_prefix(prefix) {
            return Err(
                "E474: Invalid group prefix (use key names up to 64 bytes)",
            );
        }
        let (name, extra) = quoted(rest)?;
        if word(extra.trim_start()).0 == "-in" {
            return Err("E474: A group cannot use -in");
        }
        if !extra.trim().is_empty() {
            return Err("E488: Trailing characters after group name");
        }
        if name.len() > 256 {
            return Err("E474: Group name exceeds 256 bytes");
        }
        if name.contains(['\n', '\r']) {
            return Err("E474: Group name must fit on one line");
        }
        return Ok((keys, prefix.into(), name, String::new()));
    }
    let conditions = pairs.join(" ");
    if !tail.starts_with('"') {
        return Ok((keys, tail.into(), String::new(), conditions));
    }
    let (line, rest) = quoted(tail)?;
    let rest = rest.trim_start();
    if rest.is_empty() {
        return Ok((keys, line, String::new(), conditions));
    }
    let (doc, rest) = quoted(rest)?;
    if !rest.trim().is_empty() {
        return Err("E488: Trailing characters");
    }
    Ok((keys, line, doc, conditions))
}

fn quoted(text: &str) -> Result<(String, &str), &'static str> {
    let mut chars = text.char_indices();
    if chars.next() != Some((0, '"')) {
        return Err("E474: Expected quoted binding description");
    }
    let mut out = String::new();
    while let Some((at, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &text[at + 1..])),
            '\\' => out.push(escaped(chars.next().map(|(_, c)| c))?),
            ch => out.push(ch),
        }
    }
    Err("E474: Unterminated binding string")
}

const fn escaped(ch: Option<char>) -> Result<char, &'static str> {
    match ch {
        Some('n') => Ok('\n'),
        Some('r') => Ok('\r'),
        Some('t') => Ok('\t'),
        Some(ch @ ('\\' | '"')) => Ok(ch),
        _ => Err("E474: Invalid binding escape"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unconditional_bind_passes_empty_conditions_to_fipe() {
        assert_eq!(
            super::cut("bind", r#"Q "quit" "Quit""#).unwrap(),
            r#"bind "Q" "quit" "Quit" """#
        );
    }
}
