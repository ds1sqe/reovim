//! The interim dev.2 checker adapter. Only owned messages cross its boundary.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use fipe::{
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::{Diagnostic as CoreDiagnostic, Report, Session},
    token::Span,
};
use reovim_client_api::{analysis, diagnostics::Diagnostic};
use reovim_kernel_interface::Error;
use reovim_sdk::{Typed, decode, encode};

/// Register Fipe with the generic diagnostics service at composition.
///
/// ```
/// let producer = reovim_plugin_fipe::analysis::producer();
/// assert_eq!(producer.suffix, ".fipe");
/// ```
#[must_use]
pub const fn producer() -> reovim_plugin_diagnostics::Producer {
    reovim_plugin_diagnostics::Producer {
        name: "fipe",
        suffix: ".fipe",
        options: "/self/fipe/interfaces",
        snapshots: &[],
    }
}

/// Check owned client.analysis.Input bytes and return Output bytes.
///
/// The function performs no I/O and never runs a notebook Session.
/// Interface sources are declarations only; no provider is loaded.
///
/// ```no_run
/// # use reovim_kernel_interface::Error;
/// # fn check(input: Vec<u8>) -> Result<Vec<u8>, Error> {
/// reovim_plugin_fipe::analysis::check(input)
/// # }
/// ```
///
/// # Errors
/// Invalid for malformed or out-of-bound input/output. Checking failures
/// are encoded as Output.error; diagnostic errors remain normal records.
pub fn check(bytes: Vec<u8>) -> Result<Vec<u8>, Error> {
    if !reovim_kernel_interface::value::fits(&bytes, &analysis::Input::ty()) {
        return Err(Error::Invalid);
    }
    let input: analysis::Input = decode(&bytes)?;
    drop(bytes);
    let output = analyze(&input);
    let bytes = encode(&output);
    if !reovim_kernel_interface::value::fits(&bytes, &analysis::Output::ty()) {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

const fn empty() -> analysis::Output {
    analysis::Output {
        records: Vec::new(),
        needed: Vec::new(),
        used: Vec::new(),
        accepted: false,
        error: String::new(),
    }
}

fn failure(error: String) -> analysis::Output {
    analysis::Output { error, ..empty() }
}

fn analyze(input: &analysis::Input) -> analysis::Output {
    let (declarations, mut records, accepted, mut used) =
        match declarations(input) {
            Ok(ready) => ready,
            Err(waiting) => return waiting,
        };
    let mut session = Session::new(declarations);
    let mut outcome = session.query(&input.text);
    loop {
        let request = match outcome {
            Outcome::Done(report) => {
                return reported(&report, &mut records, accepted, used);
            }
            Outcome::Request(request) => request,
        };
        let (reply, path) = match reply(input, request) {
            Ok(reply) => reply,
            Err(waiting) => return waiting,
        };
        remember(&mut used, path);
        outcome = session.reply(reply);
    }
}

fn reply(
    input: &analysis::Input,
    request: Request,
) -> Result<(Reply, String), analysis::Output> {
    let Request::File { stem } = request else {
        return Err(failure("analysis requested a runtime host call".into()));
    };
    let path = imported(&input.path, &stem);
    input
        .files
        .iter()
        .find(|file| file.path == path)
        .map(|file| (Reply::File(Some(file.text.clone())), path.clone()))
        .ok_or_else(|| analysis::Output {
            needed: alloc::vec![path],
            ..empty()
        })
}

fn remember(used: &mut Vec<String>, path: String) {
    if !used.contains(&path) {
        used.push(path);
    }
}

fn imported(path: &str, stem: &str) -> String {
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    format!("{parent}/{stem}.fipe")
}

struct Interface<'a> {
    module: &'a str,
    native: &'a str,
}

fn selected(text: &str) -> Result<Vec<Interface<'_>>, String> {
    let mut selected = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        selection(&mut selected, line)?;
    }
    Ok(selected)
}

fn selection<'a>(
    selected: &mut Vec<Interface<'a>>,
    line: &'a str,
) -> Result<(), String> {
    let (module, path) =
        line.split_once(char::is_whitespace).ok_or_else(|| {
            "interface needs a module and absolute .fipi path".to_string()
        })?;
    let native = path.trim();
    if !native.starts_with('/')
        || native.rsplit_once('.').is_none_or(|(_, ext)| ext != "fipi")
    {
        return Err(format!("{module}: expected an absolute .fipi path"));
    }
    if let Some(previous) = selected.iter().find(|old| old.module == module) {
        return Err(format!(
            "duplicate interface {module}: {} and {native}",
            previous.native
        ));
    }
    if selected.len() == 64 {
        return Err("interface selection exceeds 64 modules".into());
    }
    selected.push(Interface { module, native });
    Ok(())
}

type Ready = (Declarations, Vec<Diagnostic>, bool, Vec<String>);

fn declarations(input: &analysis::Input) -> Result<Ready, analysis::Output> {
    let selected = match selected(&input.options) {
        Ok(selected) => selected,
        Err(error) => return previous(input, error),
    };
    let needed: Vec<_> = selected
        .iter()
        .map(|i| resource(i.native))
        .filter(|path| !input.files.iter().any(|file| file.path == *path))
        .collect();
    if !needed.is_empty() {
        return Err(analysis::Output { needed, ..empty() });
    }
    match batch(&selected, &input.files) {
        Ok(declarations) => Ok((
            declarations,
            Vec::new(),
            true,
            selected.iter().map(|i| resource(i.native)).collect(),
        )),
        Err(error) => previous(input, error),
    }
}

fn previous(
    input: &analysis::Input,
    message: String,
) -> Result<Ready, analysis::Output> {
    let interfaces = selected(&input.previous).map_err(failure)?;
    let declarations =
        batch(&interfaces, &input.previous_files).map_err(failure)?;
    let mut message = message;
    message.push_str("; using last accepted interface declarations");
    let record = Diagnostic {
        source: "fipe".into(),
        from: 0,
        to: 0,
        code: Vec::new(),
        severity: 1,
        message,
        related: Vec::new(),
    };
    Ok((
        declarations,
        alloc::vec![record],
        false,
        interfaces.iter().map(|i| resource(i.native)).collect(),
    ))
}

fn resource(native: &str) -> String {
    format!("/module/fs/root{native}")
}

fn batch(
    selected: &[Interface<'_>],
    files: &[analysis::File],
) -> Result<Declarations, String> {
    let mut declarations = crate::exec::declarations()
        .map_err(|error| format!("built-in declarations: {error:?}"))?;
    for interface in selected {
        declaration(&mut declarations, interface, files)?;
    }
    Ok(declarations)
}

fn declaration(
    declarations: &mut Declarations,
    interface: &Interface<'_>,
    files: &[analysis::File],
) -> Result<(), String> {
    let path = resource(interface.native);
    let source =
        files.iter().find(|file| file.path == path).ok_or_else(|| {
            format!(
                "missing interface {} at {}",
                interface.module, interface.native
            )
        })?;
    if crate::exec::owns_module(interface.module) {
        return Err(format!(
            "interface {} conflicts with a built-in module at {}",
            interface.module, interface.native
        ));
    }
    declarations.module(interface.module, &source.text).map_err(|errors| {
        let error = &errors[0];
        let at = source
            .text
            .floor_char_boundary(error.span.start.min(source.text.len()));
        let line =
            source.text[..at].bytes().filter(|&b| b == b'\n').count() + 1;
        format!(
            "{}:{line}: interface {}: {:?}",
            interface.native, interface.module, error.reason
        )
    })
}

fn reported(
    report: &Report,
    records: &mut Vec<Diagnostic>,
    accepted: bool,
    used: Vec<String>,
) -> analysis::Output {
    for diagnostic in &report.diagnostics {
        match diagnostic_record(diagnostic) {
            Ok(record) => records.push(record),
            Err(error) => return failure(error),
        }
    }
    for warning in &report.warnings {
        records.push(record(
            warning.span,
            2,
            "ambiguous call; add explicit parentheses".into(),
        ));
    }
    if records.len() > 64 {
        return failure("analysis exceeds 64 diagnostics".into());
    }
    analysis::Output {
        records: core::mem::take(records),
        accepted,
        used,
        ..empty()
    }
}

fn diagnostic_record(
    diagnostic: &CoreDiagnostic,
) -> Result<Diagnostic, String> {
    let (span, message) = match diagnostic {
        CoreDiagnostic::Syntax(error) => (error.span, error.reason.to_string()),
        CoreDiagnostic::Resolve(error) => {
            (error.span, error.reason.to_string())
        }
        CoreDiagnostic::Type(error) => (error.span, error.reason.to_string()),
        CoreDiagnostic::Compile { span, reason, .. } => {
            (*span, reason.to_string())
        }
        CoreDiagnostic::File { stem, error } => {
            return Err(format!("import {stem}: {}", error.reason));
        }
        CoreDiagnostic::FileResolve { stem, error } => {
            return Err(format!("import {stem}: {}", error.reason));
        }
        CoreDiagnostic::FileType { stem, error } => {
            return Err(format!("import {stem}: {}", error.reason));
        }
    };
    Ok(record(span, 1, message))
}

fn record(span: Span, severity: u8, message: String) -> Diagnostic {
    Diagnostic {
        source: "fipe".into(),
        from: span.start as u64,
        to: span.end as u64,
        code: Vec::new(),
        severity,
        message,
        related: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
