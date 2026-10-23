//! Typed command providers reuse the editor's validated effect paths.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd, Ty};
use reovim_plugin_vim::bins::{canonical, declared};
use reovim_sdk::dynamic::{self, Value};
use reovim_sdk::{cell, decode, env, ops, walk::ROOT};

use crate::{E481, E492, Editor, bins, named};

pub fn dispatch(
    editor: &Editor,
    ctx: &dyn Calls,
    rd: Rd,
    input: &[u8],
) -> Result<Vec<u8>, Error> {
    editor.vim.borrow_mut().rung();
    editor.continuation.borrow_mut().take();
    let name = named(ctx, rd)?;
    let (_, declaration) = declared()
        .into_iter()
        .find(|(full, _)| *full == canonical(&name))
        .ok_or(Error::Unsupported)?;
    let input_type = bins::arguments(canonical(&name));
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
    let Ty::Record(_, fields) = &input_type else {
        return Err(Error::Invalid);
    };
    if !range.is_empty() && !fields.iter().any(|f| f.name == "address") {
        editor.fails(E481);
        return answer(&method.output, Err(E481.into()));
    }
    if bang && !fields.iter().any(|f| f.name == "bang") {
        editor.fails("E477: No ! allowed");
        return answer(&method.output, Err("E477: No ! allowed".into()));
    }
    let args = request.field("args").ok_or(Error::Invalid)?;
    if matches!(canonical(&name), "global" | "vglobal") {
        let invert = bang || canonical(&name) == "vglobal";
        return global(editor, &method.output, &range, args, invert);
    }
    let values = fields
        .iter()
        .map(|field| {
            let value = match field.name.as_str() {
                "address" => Value::Utf8(range.clone()),
                "bang" => Value::Bool(bang),
                name => args.field(name).cloned().ok_or(Error::Invalid)?,
            };
            Ok((field.name.clone(), value))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let input = dynamic::encode(&input_type, &Value::Record(values))?;
    let text =
        bins::dispatch(editor, ctx, rd, &input).inspect_err(|error| {
            editor.command_error.set(Some(*error));
        })?;
    let failed = editor.vim.borrow_mut().rung();
    if failed {
        editor.fails(&text);
    } else {
        editor.says(&text);
    }
    answer(
        &method.output,
        if failed { Err(text) } else { Ok(Value::Utf8(text)) },
    )
}

fn global(
    editor: &Editor,
    output: &Ty,
    range: &str,
    args: &Value,
    invert: bool,
) -> Result<Vec<u8>, Error> {
    let Some(Value::Utf8(spec)) = args.field("spec") else {
        return Err(Error::Invalid);
    };
    let mut vim = editor.vim.borrow_mut();
    vim.say(String::new());
    let range = if range.is_empty() {
        (0, vim.line_count() - 1)
    } else {
        match vim.lines_of(range) {
            Ok(range) => range,
            Err(_) => return answer(output, Err(vim.saying())),
        }
    };
    let picked = vim.picked(range, spec, invert);
    let message = vim.said().into();
    if vim.ringing() {
        return answer(output, Err(message));
    }
    let (lines, command) = if picked {
        let pending = vim.suspend_global();
        let (lines, command) = pending.selected();
        let result = (
            lines
                .iter()
                .map(|line| {
                    u64::try_from(*line)
                        .map(Value::U64)
                        .map_err(|_| Error::NoSpace)
                })
                .collect::<Result<Vec<_>, _>>()?,
            command.into(),
        );
        editor.continuation.replace(Some(pending));
        result
    } else {
        (Vec::new(), String::new())
    };
    answer(
        output,
        Ok(Value::Record(alloc::vec![
            ("lines".into(), Value::Sequence(lines)),
            ("command".into(), Value::Utf8(command)),
            ("message".into(), Value::Utf8(message)),
        ])),
    )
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
    /// Tree, executor and output-cell failures propagate. Vim refusals are
    /// shown in the status row with their original words.
    pub fn line(&self, ctx: &dyn Calls, line: &str) -> Result<(), Error> {
        use reovim_client_api::exec;
        use reovim_kernel_interface::Rights;
        self.continuation.borrow_mut().take();
        self.command_error.set(None);
        let (range, name, bang, tail) = reovim_plugin_vim::ex_parts(line);
        let name = canonical(name);
        let own = declared().iter().any(|(full, _)| *full == name);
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
            alloc::format!("{name} {tail}")
        } else {
            line.into()
        };
        let h = ctx.open(service, Rights::WRITE)?;
        let output = exec::Call(&mut caller, h)
            .line(exec::Line { surface: "/self/vim".into(), text });
        ops::close(ctx, h)?;
        let mut result: exec::LineResult = decode(&ops::bytes(ctx, output?)?)?;
        if result.stream != ROOT {
            let mut stream =
                reovim_sdk::cell::Open::stream(ctx, result.stream)?;
            let (bytes, _) = stream.more(ctx)?;
            stream.close(ctx)?;
            result.output.extend(bytes);
        }
        result.output = reovim_sdk::sgr::plain(&result.output);
        if result.diagnostics.starts_with("/self/vim:1:1: unknown name") {
            self.fails(&alloc::format!("{E492} {line}"));
        } else if result.tier == 2 {
            self.fails(&alloc::format!(
                "{}{}",
                result.diagnostics,
                result.fault
            ));
        } else if result.tier == 1 {
            let message = String::from_utf8_lossy(&result.output);
            self.fails(&crate::said_of(&message, true));
        } else if own && name == "point" {
            let message = String::from_utf8_lossy(&result.output);
            self.says(&crate::said_of(&message, true));
        } else if own {
            let message = self.vim.borrow_mut().saying();
            self.says(&crate::said_of(&message, true));
        } else {
            let message = String::from_utf8_lossy(&result.output);
            self.says(&crate::said_of(&message, false));
        }
        let mut shell = self.shell.borrow().clone();
        shell.refresh(ctx)?;
        self.rebased(ctx, shell.cwd())?;
        *self.shell.borrow_mut() = shell;
        let pending = self.continuation.borrow_mut().take();
        if result.tier == 0
            && let Some(pending) = pending
        {
            self.vim.borrow_mut().resume_global(pending);
            self.global_lines(ctx)?;
        }
        Ok(())
    }

    pub(super) fn command_effect(
        &self,
        ctx: &dyn Calls,
        effect: reovim_plugin_vim::Effect,
    ) -> Result<(), Error> {
        match effect {
            reovim_plugin_vim::Effect::Command(command) => {
                self.line(ctx, &command.line)?;
                self.command_error.take().map_or(Ok(()), Err)
            }
            effect => self.act(ctx, effect),
        }
    }
}

fn cut(name: &str, tail: &str) -> String {
    let mut line = String::from(name);
    let (prefix, tail) = match name {
        "bind" => tail
            .split_once(char::is_whitespace)
            .map_or((tail, ""), |(keys, line)| (keys, line.trim_start())),
        "search" => search_flag(tail),
        "point" => return alloc::format!("{name} {tail}"),
        _ if !tail.is_empty() => ("", tail),
        _ => return line,
    };
    if !prefix.is_empty() {
        line.push(' ');
        if name == "bind" {
            quote(&mut line, prefix);
        } else {
            line.push_str(prefix);
        }
    }
    line.push(' ');
    quote(&mut line, tail);
    line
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
    line.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => line.push_str("\\\\"),
            '"' => line.push_str("\\\""),
            '\n' => line.push_str("\\n"),
            '\r' => line.push_str("\\r"),
            '\t' => line.push_str("\\t"),
            ch => line.push(ch),
        }
    }
    line.push('"');
}
