//! A surface's Fipe session; each run owns its budget and resources.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;

use fipe::decl::Declarations;
use fipe::embed::{Outcome, Reply, Request};
use fipe::ir::Tables;
use fipe::session::{Diagnostic, Report, Session};
use fipe::token::Source;
use fipe::value::{Prelude, Value};
use fipe::vm::{Machine, Stop};
use reovim_client_api::exec::LineResult;
use reovim_kernel_interface::{Calls, Decl, Error, Op, Out, Ty};
use reovim_sdk::dynamic::{self, Value as Wire};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};

use crate::value::{CallError, Mapping, OwnedResources, Resources};

mod fault;

struct Api {
    pub home: &'static str,
    pub decl: Decl,
    text: String,
}

pub struct Stepped {
    report: Report,
    path: String,
    text: String,
    located: bool,
    line: LineResult,
    program: Option<fipe::mir::Program>,
    machine: Machine,
    resources: Option<OwnedResources>,
    request: Option<Request>,
    result: Option<Result<Value, fipe::vm::Fault>>,
    pub steps: u64,
}

pub struct Executor {
    startup: Option<fn(&str, bool)>,
    pub session: Session,
    declarations: Declarations,
    pub commands: Vec<reovim_client_api::exec::Command>,
    pub surface: String,
    pub loaded: Vec<reovim_client_api::exec::Command>,
    pub scope: crate::scope::Scope,
    apis: Vec<Api>,
    cells: alloc::rc::Rc<cell::Cells>,
    machine: Machine,
    run: Cell<u32>,
}

impl Executor {
    pub fn new(
        surface: &str,
        cells: alloc::rc::Rc<cell::Cells>,
        declarations: Declarations,
    ) -> Result<Self, Error> {
        Self::new_observed(surface, cells, declarations, None)
    }

    pub fn new_observed(
        surface: &str,
        cells: alloc::rc::Rc<cell::Cells>,
        declarations: Declarations,
        startup: Option<fn(&str, bool)>,
    ) -> Result<Self, Error> {
        let apis = crate::startup_observed(startup, "fipe.catalog", apis);
        let commands =
            crate::startup_observed(startup, "fipe.metadata", || {
                crate::commands::metadata(&declarations, surface)
            });
        let session =
            crate::startup_observed(startup, "fipe.session_imports", || {
                crate::commands::session(declarations.clone(), surface)
            })?;
        Ok(Self {
            startup,
            session,
            declarations,
            commands,
            surface: surface.into(),
            loaded: Vec::new(),
            scope: crate::scope::Scope::default(),
            apis,
            cells,
            machine: Machine::new(None),
            run: Cell::new(0),
        })
    }

    pub fn metadata(&self) -> Vec<reovim_client_api::exec::Command> {
        self.commands.iter().chain(&self.loaded).cloned().collect()
    }

    fn check(
        &mut self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        provided: Option<(&str, &str)>,
    ) -> Report {
        let mut outcome = self.session.line(text);
        loop {
            let request = match outcome {
                Outcome::Done(report) => return report,
                Outcome::Request(request) => request,
            };
            let reply = checking_reply(ctx, path, request, provided);
            outcome = self.session.reply(reply);
        }
    }

    pub fn run(
        &mut self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        budget: u64,
    ) -> Result<(Report, LineResult), Error> {
        self.execute_line(ctx, path, text, None, budget, false)
    }

    pub fn load(
        &mut self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        budget: u64,
    ) -> Result<(Report, LineResult), Error> {
        let stem = stem(path)?;
        self.execute_line(
            ctx,
            path,
            &format!("use {stem}"),
            Some((stem, text)),
            budget,
            false,
        )
    }

    pub fn line(
        &mut self,
        ctx: &dyn Calls,
        label: &str,
        text: &str,
        budget: u64,
    ) -> Result<LineResult, Error> {
        let path =
            if label.is_empty() { self.surface.clone() } else { label.into() };
        self.execute_line(ctx, &path, text, None, budget, !label.is_empty())
            .map(|(_, result)| result)
    }

    fn execute_line(
        &mut self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        provided: Option<(&str, &str)>,
        budget: u64,
        located: bool,
    ) -> Result<(Report, LineResult), Error> {
        let mut run =
            self.prepare(ctx, path, text, provided, budget, located)?;
        crate::startup_observed(self.startup, "fipe.vm", || {
            self.advance_all(ctx, &mut run)
        })?;
        self.finish(ctx, run)
    }

    fn advance_all(
        &self,
        ctx: &dyn Calls,
        run: &mut Stepped,
    ) -> Result<(), Error> {
        while !self.advance(ctx, run)? {}
        Ok(())
    }

    pub fn prepare(
        &mut self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        provided: Option<(&str, &str)>,
        budget: u64,
        located: bool,
    ) -> Result<Stepped, Error> {
        let report =
            crate::startup_observed(self.startup, "fipe.check", || {
                self.check(ctx, path, text, provided)
            });
        let mut output = String::new();
        let mut spans = Vec::new();
        for diagnostic in &report.diagnostics {
            let message = diagnostic_line(ctx, path, text, diagnostic);
            record_diagnostic(&mut spans, diagnostic, &message)?;
            output.push_str(&message);
        }
        let mut line = LineResult {
            runtime: Vec::new(),
            spans,
            values: Vec::new(),
            output: Vec::new(),
            diagnostics: output,
            fault: String::new(),
            tier: 2,
            stream: ROOT,
        };
        let program =
            crate::startup_observed(self.startup, "fipe.compile", || {
                report.unit.as_ref().map(fipe::compile::compile)
            });
        let resources = Resources::new(ctx, self.next_run()?).suspend();
        let mut machine =
            core::mem::replace(&mut self.machine, Machine::new(None));
        machine.set_budget(Some(budget));
        if let Some(program) = &program {
            line.tier = 0;
            machine.begin(program);
        }
        Ok(Stepped {
            report,
            path: path.into(),
            text: text.into(),
            located,
            line,
            program,
            machine,
            resources: Some(resources),
            request: None,
            result: None,
            steps: 0,
        })
    }

    pub fn advance(
        &self,
        ctx: &dyn Calls,
        run: &mut Stepped,
    ) -> Result<bool, Error> {
        if run.program.is_none() || run.result.is_some() {
            return Ok(true);
        }
        let owned = run.resources.take().ok_or(Error::Invalid)?;
        let mut resources = Resources::restore(ctx, owned);
        let done = advance_one(self, run, &mut resources);
        run.resources = Some(resources.suspend());
        Ok(done)
    }

    pub fn interrupt(&mut self, ctx: &dyn Calls, mut run: Stepped) {
        if let Some(withdrawn) =
            run.report.accepted.and_then(|line| self.session.withdraw(line))
        {
            run.machine.withdraw(&withdrawn);
        }
        if let Some(resources) = run.resources.take() {
            drop(Resources::restore(ctx, resources));
        }
        self.machine = run.machine;
    }

    pub fn finish(
        &mut self,
        ctx: &dyn Calls,
        run: Stepped,
    ) -> Result<(Report, LineResult), Error> {
        let Stepped {
            mut report,
            path,
            text,
            located,
            mut line,
            program,
            mut machine,
            resources,
            result,
            ..
        } = run;
        let mut resources =
            Resources::restore(ctx, resources.ok_or(Error::Invalid)?);
        let Some(program) = program else {
            self.machine = machine;
            return Ok((report, line));
        };
        let mut result = result.ok_or(Error::Invalid)?;
        let unit = report.unit.as_ref().ok_or(Error::Invalid)?;
        let tables = program.tables.borrow();
        let result_type = Prelude::new(&tables).result;
        line.tier = u8::from(machine.lines().iter().any(|(_, value)| {
            matches!(value, Value::Record(record)
                if Some(record.meaning) == result_type
                    && record.constructor == 1)
        }));
        let follow = result.is_ok() && line.tier == 0;
        match output_lines(
            (&report, &text),
            &tables,
            self,
            machine.lines(),
            &mut resources,
            &mut line,
            follow,
        ) {
            Ok(stream) => line.stream = stream,
            Err(fault) => result = Err(fault),
        }
        let runtime = result.as_ref().err().map_or(Ok(None), |fault| {
            fault::diagnostic(unit, report.offset, &text, fault)
        });
        let local = runtime.as_ref().is_ok_and(Option::is_some);
        let fault_message = result.as_ref().err().map(|fault| {
            reported_fault(
                &path,
                &text,
                report.offset,
                fault,
                &tables,
                located && local,
            )
        });
        drop(tables);
        if fault_message.is_some()
            && let Some(withdrawn) =
                report.accepted.and_then(|line| self.session.withdraw(line))
        {
            machine.withdraw(&withdrawn);
        }
        self.machine = machine;
        if let Some(message) = fault_message {
            line.fault.clone_from(&message);
            line.tier = 2;
            let log = cell::resolve(ctx, ROOT, "/sys/log")?;
            ops::put(ctx, log, format!("fipe: {message}").into_bytes())?;
            report.unit = None;
        }
        line.runtime = runtime?.into_iter().collect();
        Ok((report, line))
    }

    pub fn invoke(
        &self,
        ctx: &dyn Calls,
        export: &crate::export::Export,
        bytes: &[u8],
        budget: u64,
    ) -> Result<Vec<u8>, Error> {
        let program = &export.program;
        let input = &Ty::Record("Args".into(), export.arguments.clone());
        let Wire::Record(values) = dynamic::decode(input, bytes)? else {
            return Err(Error::Invalid);
        };
        let Ty::Record(_, fields) = input else { return Err(Error::Invalid) };
        let mut resources = Resources::new(ctx, self.next_run()?);
        let args = {
            let tables = program.tables.borrow();
            let mut mapping = Mapping {
                tables: &tables,
                home: "",
                resources: &mut resources,
            };
            fields
                .iter()
                .zip(values)
                .map(|(field, (_, value))| mapping.lift(&field.ty, value))
                .collect::<Result<Vec<_>, _>>()?
        };
        let input = match args.as_slice() {
            [] => Value::Unit,
            [value] => value.clone(),
            _ => Value::Tuple(alloc::rc::Rc::new(args)),
        };
        let mut machine = Machine::new(Some(budget));
        let outcome = machine
            .run_with_input(program, input)
            .map_err(|_| Error::Invalid)?;
        let result = self.drive(program, &mut machine, &mut resources, outcome);
        let value = match result {
            Ok(value) => value,
            Err(fault) => {
                let message =
                    fault_line(&export.path, &fault, &program.tables.borrow());
                let log = cell::resolve(ctx, ROOT, "/sys/log")?;
                ops::put(ctx, log, format!("fipe: {message}").into_bytes())?;
                return Err(Error::Invalid);
            }
        };
        let tables = program.tables.borrow();
        let mapping =
            Mapping { tables: &tables, home: "", resources: &mut resources };
        let value = mapping.to_wire(&export.result, &value)?;
        let bytes = dynamic::encode(&export.result, &value)?;
        Ok(bytes)
    }

    fn next_run(&self) -> Result<u32, Error> {
        let run = self.run.get().checked_add(1).ok_or(Error::NoSpace)?;
        self.run.set(run);
        Ok(run)
    }

    fn drive(
        &self,
        program: &fipe::mir::Program,
        machine: &mut Machine,
        resources: &mut Resources<'_>,
        mut outcome: Outcome<Result<Value, fipe::vm::Fault>>,
    ) -> Result<Value, fipe::vm::Fault> {
        loop {
            let request = match outcome {
                Outcome::Done(result) => return result,
                Outcome::Request(request) => request,
            };
            let reply =
                self.answer(&program.tables.borrow(), request, resources);
            outcome = machine.reply(program, reply);
        }
    }

    fn answer(
        &self,
        tables: &Tables,
        request: Request,
        resources: &mut Resources<'_>,
    ) -> Reply {
        let Request::Call { declaration, arguments, environment } = request
        else {
            return Reply::File(None);
        };
        let pairs = environment
            .into_iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::Text(text) => text.as_ref().clone(),
                    value => fipe::value::structural::show(&value, tables),
                };
                (tables.keys[key].clone(), value)
            })
            .collect();
        let _scope = self.scope.enter(pairs);
        let declared = &tables.declarations[declaration];
        let namespace = &tables.namespaces[declared.namespace];
        let result = self.call(
            tables,
            namespace,
            &declared.label,
            &arguments,
            resources,
        );
        Reply::Value(
            result.map_err(|e| format!("{namespace}.{}: {e}", declared.label)),
        )
    }

    fn resource(
        &self,
        args: &[Value],
        resources: &mut Resources<'_>,
    ) -> Result<Value, CallError> {
        let [Value::Text(path)] = args else {
            return Err(Error::Invalid.into());
        };
        let cwd = crate::write::from(resources.ctx, &self.surface, path)?;
        let rd = cell::resolve(resources.ctx, cwd, path)?;
        resources.open(rd).map_err(Into::into)
    }

    fn pour(
        &self,
        args: &[Value],
        resources: &mut Resources<'_>,
    ) -> Result<Value, CallError> {
        let [Value::Text(path), source] = args else {
            return Err(Error::Invalid.into());
        };
        let source_rd = resources.rd(source)?;
        let rd = crate::write::pour(
            resources.ctx,
            &self.surface,
            path,
            source_rd,
            &self.cells,
        )?;
        if let Err(error) = resources.transfer(source) {
            let _ = self.cells.close(resources.ctx, rd);
            return Err(error);
        }
        resources
            .stream(rd)
            .inspect_err(|_| {
                let _ = self.cells.close(resources.ctx, rd);
            })
            .map_err(Into::into)
    }

    fn call(
        &self,
        tables: &Tables,
        namespace: &str,
        name: &str,
        args: &[Value],
        resources: &mut Resources<'_>,
    ) -> Result<Value, CallError> {
        if namespace == "sdk" && name == "resource" {
            return self.resource(args, resources);
        }
        if namespace == "coreutils" && name == "pour" {
            return self.pour(args, resources);
        }
        if namespace == "coreutils" && matches!(name, "put" | "append") {
            return crate::write::write(
                resources.ctx,
                &self.surface,
                name,
                args,
            )
            .map(|()| Value::Unit)
            .map_err(Into::into);
        }
        if matches!(namespace, "cli" | "cli.env") {
            return crate::commands::call(
                resources.ctx,
                &self.surface,
                namespace,
                name,
                args,
                &self.metadata(),
            )
            .map_err(Into::into);
        }
        let api = self
            .apis
            .iter()
            .find(|api| namespace == format!("{}.{}", api.home, api.decl.api));
        let Some(api) = api else {
            return crate::command::call(
                &self.declarations,
                tables,
                &self.surface,
                namespace,
                Some(name),
                args,
                resources,
            );
        };
        if name == "at" {
            return at(api, args, resources).map_err(Into::into);
        }
        let (handle, args) = args.split_first().ok_or(Error::Invalid)?;
        let h = resources.handle(handle)?;
        let method = api
            .decl
            .methods
            .iter()
            .find(|m| m.name == name)
            .ok_or(Error::Unsupported)?;
        let mut mapping = Mapping { tables, home: api.home, resources };
        let input = arguments(&mapping, &method.input, args)?;
        let input = dynamic::encode(&method.input, &input)?;
        let out = mapping.resources.ctx.submit(Op::Call {
            h,
            api: api.decl.hash(),
            method: method.number,
            input,
        });
        let Out::Bytes(out) = ops::ready(out)? else {
            return Err(Error::Invalid.into());
        };
        mapping
            .lift(&method.output, dynamic::decode(&method.output, &out)?)
            .map_err(Into::into)
    }
}

pub const MAX_LOCATED_VALUES: usize = 4096;
pub const MAX_OUTPUT_BYTES: usize = 1_048_576;

fn advance_one(
    executor: &Executor,
    run: &mut Stepped,
    resources: &mut Resources<'_>,
) -> bool {
    if let Some(request) = run.request.take() {
        let program = run.program.as_ref().expect("prepared program");
        let reply =
            executor.answer(&program.tables.borrow(), request, resources);
        run.machine.answer(reply);
        return false;
    }
    run.steps = run.steps.saturating_add(1);
    match run.machine.next_stop() {
        Stop::Before(_) | Stop::After(_, _) => false,
        Stop::Request(request) => {
            run.request = Some(request);
            false
        }
        Stop::Done(result) => {
            run.result = Some(result);
            true
        }
    }
}

fn output_lines(
    (report, text): (&Report, &str),
    tables: &Tables,
    executor: &Executor,
    lines: &[(usize, Value)],
    resources: &mut Resources<'_>,
    output: &mut LineResult,
    follow: bool,
) -> Result<reovim_kernel_interface::Rd, fipe::vm::Fault> {
    let mut stream = None;
    for (node, value) in lines.iter().filter(|(_, value)| *value != Value::Unit)
    {
        let follows = crate::command::stream_line(report, tables, *node);
        if follows && stream.is_some() {
            return Err(presentation_fault(
                tables,
                *node,
                "a line can return only one stream".into(),
            ));
        }
        if follows {
            stream = Some((*node, value));
            continue;
        }
        let shown = crate::command::output(
            &executor.declarations,
            report,
            tables,
            *node,
            &executor.surface,
            value,
            resources,
        )
        .map_err(|error| {
            presentation_fault(tables, *node, error.to_string())
        })?;
        let bytes = shown.unwrap_or_else(|| {
            let mut text = fipe::value::structural::show(value, tables);
            text.push('\n');
            text.into_bytes()
        });
        if bytes.is_empty() {
            continue;
        }
        if output.values.len() == MAX_LOCATED_VALUES
            || output.output.len() + bytes.len() > MAX_OUTPUT_BYTES
        {
            return Err(presentation_fault(
                tables,
                *node,
                "unit output limit exceeded".into(),
            ));
        }
        let (line, _) = Source::new(text).line_col(
            tables.nodes[*node].span.start.saturating_sub(report.offset),
        );
        let failed = matches!(value, Value::Record(record)
            if Some(record.meaning) == Prelude::new(tables).result
                && record.constructor == 1);
        output.values.push(reovim_client_api::exec::Located {
            line: line as u64,
            tier: u8::from(failed),
            output: bytes.clone(),
        });
        output.output.extend(bytes);
    }
    let Some((node, value)) = stream.filter(|_| follow) else {
        return Ok(ROOT);
    };
    resources
        .transfer(value)
        .map_err(|error| presentation_fault(tables, node, error.to_string()))
}

fn presentation_fault(
    tables: &Tables,
    node: usize,
    message: String,
) -> fipe::vm::Fault {
    fipe::vm::Fault {
        span: tables.nodes[node].span,
        namespace: tables.nodes[node].namespace,
        reason: fipe::value::Reason::Host(message),
    }
}

fn reported_fault(
    path: &str,
    text: &str,
    offset: usize,
    fault: &fipe::vm::Fault,
    tables: &Tables,
    located: bool,
) -> String {
    if !located {
        return fault_line(path, fault, tables);
    }
    let (line, col) =
        Source::new(text).line_col(fault.span.start.saturating_sub(offset));
    format!("{path}:{line}:{col}: {}", visible(&fault.reason.to_string()))
}

fn fault_line(path: &str, fault: &fipe::vm::Fault, tables: &Tables) -> String {
    let namespace = &tables.namespaces[fault.namespace];
    let reason = visible(&fault.reason.to_string());
    format!(
        "{path} [{namespace}:{}..{}]: {reason}",
        fault.span.start, fault.span.end
    )
}

fn visible(text: &str) -> String {
    let mut output = String::new();
    for ch in text.chars() {
        if ch.is_control() {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
    output
}

fn at(
    api: &Api,
    args: &[Value],
    resources: &mut Resources<'_>,
) -> Result<Value, Error> {
    let [Value::Text(path)] = args else { return Err(Error::Invalid) };
    let rd = cell::resolve(resources.ctx, ROOT, path)?;
    if !ops::info(resources.ctx, rd)?.apis.contains(&api.decl.hash()) {
        return Err(Error::Unsupported);
    }
    resources.open(rd)
}

fn checking_reply(
    ctx: &dyn Calls,
    path: &str,
    request: Request,
    provided: Option<(&str, &str)>,
) -> Reply {
    match request {
        Request::File { stem } => Reply::File(
            provided
                .filter(|(name, _)| *name == stem)
                .map(|(_, text)| text.to_string())
                .or_else(|| file(ctx, path, &stem)),
        ),
        Request::Call { .. } => {
            Reply::Value(Err("host call during checking".into()))
        }
    }
}

fn arguments(
    mapping: &Mapping<'_, '_>,
    ty: &Ty,
    args: &[Value],
) -> Result<Wire, Error> {
    match (ty, args) {
        (Ty::Unit, []) => Ok(Wire::Unit),
        (Ty::Record(_, fields), args) if fields.len() == args.len() => {
            let values = fields
                .iter()
                .zip(args)
                .map(|(f, v)| Ok((f.name.clone(), mapping.to_wire(&f.ty, v)?)));
            Ok(Wire::Record(values.collect::<Result<_, Error>>()?))
        }
        (ty, [value]) => mapping.to_wire(ty, value),
        _ => Err(Error::Invalid),
    }
}

pub fn stem(path: &str) -> Result<&str, Error> {
    let name = path.rsplit('/').next().ok_or(Error::Invalid)?;
    let (stem, extension) = name.rsplit_once('.').ok_or(Error::Invalid)?;
    if !extension.eq_ignore_ascii_case("fipe") {
        return Err(Error::Invalid);
    }
    Ok(stem)
}

pub fn read(ctx: &dyn Calls, path: &str) -> Result<String, Error> {
    let rd = cell::resolve(ctx, ROOT, path)?;
    String::from_utf8(ops::bytes(ctx, rd)?).map_err(|_| Error::Invalid)
}

fn file(ctx: &dyn Calls, path: &str, stem: &str) -> Option<String> {
    let (parent, _) = path.rsplit_once('/')?;
    read(ctx, &format!("{parent}/{stem}.fipe")).ok()
}

fn record_diagnostic(
    spans: &mut Vec<reovim_client_api::exec::Diagnostic>,
    diagnostic: &Diagnostic,
    message: &str,
) -> Result<(), Error> {
    let Some(span) = diagnostic_span(diagnostic) else { return Ok(()) };
    if spans.len() == 4096 {
        return Err(Error::NoSpace);
    }
    let mut end = message.len().min(4096);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    spans.push(reovim_client_api::exec::Diagnostic {
        from: span.start as u64,
        to: span.end as u64,
        severity: 2,
        text: message[..end].into(),
    });
    Ok(())
}

const fn diagnostic_span(diagnostic: &Diagnostic) -> Option<fipe::token::Span> {
    match diagnostic {
        Diagnostic::Syntax(e) => Some(e.span),
        Diagnostic::Resolve(e) => Some(e.span),
        Diagnostic::Type(e) => Some(e.span),
        Diagnostic::Compile { span, .. } => Some(*span),
        Diagnostic::File { .. }
        | Diagnostic::FileResolve { .. }
        | Diagnostic::FileType { .. } => None,
    }
}

fn diagnostic_line(
    ctx: &dyn Calls,
    path: &str,
    text: &str,
    diagnostic: &Diagnostic,
) -> String {
    let (stem, span, message) = match diagnostic {
        Diagnostic::Syntax(e) => (None, e.span, e.reason.to_string()),
        Diagnostic::Resolve(e) => (None, e.span, e.reason.to_string()),
        Diagnostic::Type(e) => (None, e.span, e.reason.to_string()),
        Diagnostic::Compile { span, reason, .. } => {
            (None, *span, reason.to_string())
        }
        Diagnostic::File { stem, error } => {
            (Some(stem), error.span, error.reason.to_string())
        }
        Diagnostic::FileResolve { stem, error } => {
            (Some(stem), error.span, error.reason.to_string())
        }
        Diagnostic::FileType { stem, error } => {
            (Some(stem), error.span, error.reason.to_string())
        }
    };
    let imported = stem.and_then(|stem| file(ctx, path, stem));
    let source = imported.as_deref().unwrap_or(text);
    let (line, col) = Source::new(source).line_col(span.start);
    let name = stem.map_or_else(|| path.to_string(), |s| format!("{s}.fipe"));
    let message = if message == "unknown name" {
        let spelling =
            Source::new(source).slice(span).unwrap_or("<unavailable>");
        format!("{message}: {}", visible(spelling))
    } else {
        visible(&message)
    };
    format!("{name}:{line}:{col}: {message}\n")
}

pub fn owns_module(name: &str) -> bool {
    crate::commands::owns_module(name)
        || apis()
            .iter()
            .any(|api| name == format!("{}.{}", api.home, api.decl.api))
}

pub fn declarations() -> Result<Declarations, Error> {
    declarations_observed(None)
}

pub fn declarations_observed(
    observer: Option<fn(&str, bool)>,
) -> Result<Declarations, Error> {
    let mut declarations = crate::startup_observed(
        observer,
        "fipe.prelude_parse",
        Declarations::new,
    );
    crate::startup_observed(observer, "fipe.command_decls", || {
        crate::commands::declarations(&mut declarations)
    })?;
    let apis = crate::startup_observed(observer, "fipe.decl_catalog", apis);
    crate::startup_observed(observer, "fipe.api_decls", || {
        for api in apis {
            let name = format!("{}.{}", api.home, api.decl.api);
            declarations
                .module(&name, &api.text)
                .map_err(|_| Error::Invalid)?;
        }
        Ok::<(), Error>(())
    })?;
    Ok(declarations)
}

fn apis() -> Vec<Api> {
    use reovim_client_api as client;
    use reovim_text_api as text;
    let mut apis = Vec::new();
    let mut add = |home, decl, text| apis.push(Api { home, decl, text });
    add("client", client::clipboard::decl(), client::clipboard::text("client"));
    add(
        "git",
        reovim_git_api::git_open::decl(),
        reovim_git_api::git_open::text("git"),
    );
    add(
        "git",
        reovim_git_api::repository::decl(),
        reovim_git_api::repository::text("git"),
    );
    add(
        "git",
        reovim_git_api::result::decl(),
        reovim_git_api::result::text("git"),
    );
    add(
        "mesh",
        reovim_mesh_api::mesh_open::decl(),
        reovim_mesh_api::mesh_open::text("mesh"),
    );
    add(
        "mesh",
        reovim_mesh_api::mesh::decl(),
        reovim_mesh_api::mesh::text("mesh"),
    );
    add("text", text::open::decl(), text::open::text("text"));
    add("text", text::text::decl(), text::text::text("text"));
    add("text", text::history::decl(), text::history::text("text"));
    add("text", text::publish::decl(), text::publish::text("text"));
    add("text", text::refresh::decl(), text::refresh::text("text"));
    add(
        "search",
        reovim_search_api::search::decl(),
        reovim_search_api::search::text("search"),
    );
    spell_apis(&mut add);
    chrome_apis(&mut add);
    add("client", client::keyboard::decl(), client::keyboard::text("client"));
    add(
        "client",
        client::keyboard_consumer::decl(),
        client::keyboard_consumer::text("client"),
    );
    add(
        "client",
        client::windows::windows::decl(),
        client::windows::windows::text("client"),
    );
    add(
        "client",
        client::windows::tabs::decl(),
        client::windows::tabs::text("client"),
    );
    add(
        "client",
        client::windows::window_looks::decl(),
        client::windows::window_looks::text("client"),
    );
    add("client", client::window::decl(), client::window::text("client"));
    add("client", client::display::decl(), client::display::text("client"));
    add("client", client::looks::decl(), client::looks::text("client"));
    add("client", client::folds::decl(), client::folds::text("client"));
    add("client", client::directory::decl(), client::directory::text("client"));
    add(
        "client",
        client::windows::command_line::decl(),
        client::windows::command_line::text("client"),
    );
    add("client", client::open::decl(), client::open::text("client"));
    add("client", client::buffers::decl(), client::buffers::text("client"));
    add("client", client::draft::decl(), client::draft::text("client"));
    add("client", client::resolver::decl(), client::resolver::text("client"));
    add("client", client::pairs::decl(), client::pairs::text("client"));
    add("client", client::saving::decl(), client::saving::text("client"));
    add("client", client::git::decl(), client::git::text("client"));
    add(
        "client",
        client::diagnostics::decl(),
        client::diagnostics::text("client"),
    );
    add("client", client::exec::decl(), client::exec::text("client"));
    add("client", client::execution::decl(), client::execution::text("client"));
    add("client", client::notebook::decl(), client::notebook::text("client"));
    add("client", client::jobs::decl(), client::jobs::text("client"));
    add("client", client::job::decl(), client::job::text("client"));
    add(
        "sdk",
        reovim_sdk::progress::progress::decl(),
        reovim_sdk::progress::progress::text("sdk"),
    );
    add("client", client::analysis::decl(), client::analysis::text("client"));
    add("sdk", reovim_sdk::env::env::decl(), reovim_sdk::env::env::text("sdk"));
    apis
}

fn spell_apis(add: &mut impl FnMut(&'static str, Decl, String)) {
    use reovim_spell_api as spell;
    add("spell", spell::spell_open::decl(), spell::spell_open::text("spell"));
    add(
        "spell",
        spell::spell_personal::decl(),
        spell::spell_personal::text("spell"),
    );
    add("spell", spell::spell::decl(), spell::spell::text("spell"));
    add("spell", spell::spell_query::decl(), spell::spell_query::text("spell"));
    add(
        "spell",
        spell::spell_format::decl(),
        spell::spell_format::text("spell"),
    );
}

fn chrome_apis(add: &mut impl FnMut(&'static str, Decl, String)) {
    use reovim_client_api as client;
    add(
        "client",
        client::chrome::regions::decl(),
        client::chrome::regions::text("client"),
    );
    add(
        "client",
        client::chrome::minibuffer::decl(),
        client::chrome::minibuffer::text("client"),
    );
    add(
        "client",
        client::chrome::prompt::decl(),
        client::chrome::prompt::text("client"),
    );
    add(
        "client",
        client::chrome::messages::decl(),
        client::chrome::messages::text("client"),
    );
    add(
        "client",
        client::chrome::notification::decl(),
        client::chrome::notification::text("client"),
    );
    add(
        "client",
        client::chrome::theme::decl(),
        client::chrome::theme::text("client"),
    );
}

pub fn declared_type(namespace: &str, name: &str) -> Result<Ty, Error> {
    let api = apis()
        .into_iter()
        .find(|api| namespace == format!("{}.{}", api.home, api.decl.api))
        .ok_or(Error::Invalid)?;
    let qualified = format!("{}.{name}", api.decl.api);
    let records = api.decl.records.into_iter().map(|(name, fields)| {
        Ty::Record(format!("{}.{name}", api.decl.api), fields)
    });
    let methods = api
        .decl
        .methods
        .into_iter()
        .flat_map(|method| [method.input, method.output]);
    records
        .chain(methods)
        .find_map(|ty| named_type(&ty, &qualified))
        .ok_or(Error::Invalid)
}

fn named_type(ty: &Ty, wanted: &str) -> Option<Ty> {
    match ty {
        Ty::Record(name, fields) | Ty::Choice(name, fields) => {
            if name == wanted {
                return Some(ty.clone());
            }
            fields.iter().find_map(|field| named_type(&field.ty, wanted))
        }
        Ty::Array(_, item) | Ty::Sequence(_, item) => named_type(item, wanted),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
