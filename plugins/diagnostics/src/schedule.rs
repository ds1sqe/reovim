use alloc::{format, string::String, vec::Vec};

use reovim_client_api::{analysis, diagnostics::Snapshot, job, jobs};
use reovim_kernel_interface::{Calls, Error, Kind, Rd, Rights};
use reovim_sdk::{Typed, cell, decode, encode, ops, walk::ROOT};

use crate::{
    Active, Diagnostics, Failure, FailureKind, Installed, Served,
    resource::generation, text,
};

const DEBOUNCE: u64 = 150_000_000;
const INPUT_BYTES: usize = crate::input::BYTES;

impl Diagnostics {
    /// Discover drafts, admit checks and collect completions off drawing.
    ///
    /// `ctx` is this service's Module context, supplied by composition.
    /// `now` is the Client monotonic clock in nanoseconds. Call between
    /// input turns; never call from a frame/read callback.
    ///
    /// ```no_run
    /// # fn step(service: &reovim_plugin_diagnostics::Diagnostics,
    /// # ctx: &dyn reovim_kernel_interface::Calls, now: u64) {
    /// service.tick(ctx, now).unwrap();
    /// # }
    /// ```
    ///
    /// # Errors
    /// Structural discovery failures. Individual check/input failures
    /// remain visible on their Buffer resource and do not stop others.
    pub fn tick(&self, ctx: &dyn Calls, now: u64) -> Result<(), Error> {
        self.discover(ctx, now)?;
        let mut served = core::mem::take(&mut *self.served.borrow_mut());
        served.retain_mut(|held| step(ctx, held, now));
        self.served.borrow_mut().extend(served);
        Ok(())
    }

    fn discover(&self, ctx: &dyn Calls, now: u64) -> Result<(), Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let drafts = ops::children(ctx, list)?;
        self.others.borrow_mut().retain(|rd, _| drafts.contains(rd));
        for draft in drafts {
            self.discover_one(ctx, draft, now)?;
        }
        Ok(())
    }

    fn discover_one(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        now: u64,
    ) -> Result<(), Error> {
        let info = ops::info(ctx, rd)?;
        let Some(name) = info.name else { return Ok(()) };
        match self.came(ctx, &name, now) {
            Ok(_) | Err(Error::Unsupported | Error::Invalid) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn step(ctx: &dyn Calls, held: &mut Served, now: u64) -> bool {
    if ops::info(ctx, held.draft).is_err() {
        retire(ctx, held);
        return false;
    }
    if let Err(error) = observe(ctx, held, now) {
        failed(ctx, held, error, "cannot capture analysis configuration");
        return true;
    }
    if let Some(active) = held.active.take() {
        collect(ctx, held, active);
    }
    if held.active.is_none() && held.pending && now >= held.due {
        begin(ctx, held);
    }
    crate::publication::publish(ctx, held);
    true
}

fn retire(ctx: &dyn Calls, held: &mut Served) {
    if let Some(active) = held.active.take() {
        let _ = ops::close(ctx, active.handle);
    }
    let _ = ctx.unregister(held.node);
}

fn observe(ctx: &dyn Calls, held: &mut Served, now: u64) -> Result<(), Error> {
    let version = generation(ctx, held.draft)?;
    let options = cell::resolve(ctx, ROOT, held.producer.options)?;
    let stamp = ops::info(ctx, options)?.mtime;
    let paths: Vec<_> = held.files.keys().cloned().collect();
    let observed = crate::input::keys(ctx, &paths);
    if version == held.generation
        && stamp == held.options_version
        && observed == held.observed
    {
        return Ok(());
    }
    let bytes = ops::bytes(ctx, options)?;
    if ops::info(ctx, options)?.mtime != stamp {
        return Err(Error::Stale);
    }
    held.options = String::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    held.options_version = stamp;
    held.observed = observed;
    held.generation = version;
    held.pending = true;
    held.due = now.saturating_add(DEBOUNCE);
    held.failure = None;
    changed(ctx, held);
    Ok(())
}

fn begin(ctx: &dyn Calls, held: &mut Served) {
    held.pending = false;
    let started = captured(ctx, held).and_then(|input| {
        let handle = started(ctx, held.producer.name, &input)?;
        Ok(Active {
            generation: held.generation,
            options_version: held.options_version,
            input,
            handle,
            rounds: 1,
        })
    });
    match started {
        Ok(active) => held.active = Some(active),
        Err(error) => failed(ctx, held, error, "cannot start analysis"),
    }
}

fn captured(
    ctx: &dyn Calls,
    held: &mut Served,
) -> Result<analysis::Input, Error> {
    let text =
        String::from_utf8(crate::input::bytes(ctx, held.draft, INPUT_BYTES)?)
            .map_err(|_| Error::Invalid)?;
    if generation(ctx, held.draft)? != held.generation {
        return Err(Error::Stale);
    }
    let paths: Vec<_> = held.files.keys().cloned().collect();
    for path in paths {
        if fetched(ctx, held, &path).is_err() {
            held.files.remove(&path);
        }
    }
    held.observed =
        held.files.values().map(|f| Some((f.source, f.version))).collect();
    Ok(analysis::Input {
        path: held.path.clone(),
        text,
        options: held.options.clone(),
        files: held.files.values().cloned().collect(),
        previous: held.previous.clone(),
        previous_files: held.previous_files.clone(),
    })
}

fn started(
    ctx: &dyn Calls,
    producer: &str,
    input: &analysis::Input,
) -> Result<reovim_kernel_interface::Handle, Error> {
    let jobs = cell::resolve(ctx, ROOT, "/self/dev/jobs")?;
    let request =
        jobs::Request { producer: producer.into(), input: encode(input) };
    let rd = decode(&ops::call(
        ctx,
        jobs,
        jobs::hash(),
        &jobs::decl().methods[0],
        encode(&request),
    )?)?;
    ctx.open(rd, Rights::READ)
}

fn collect(ctx: &dyn Calls, held: &mut Served, mut active: Active) {
    let status = job::Call(&mut { ctx }, active.handle).poll();
    let status = match status {
        Ok(status) if !status.done => {
            held.active = Some(active);
            return;
        }
        Ok(status) => status,
        Err(error) => {
            let _ = ops::close(ctx, active.handle);
            refused(ctx, held, &active, error, "analysis job failed");
            return;
        }
    };
    let _ = ops::close(ctx, active.handle);
    if active.generation != held.generation
        || active.options_version != held.options_version
    {
        return;
    }
    if !status.error.is_empty() {
        failed(
            ctx,
            held,
            Error::Invalid,
            &format!("analysis: {}", status.error),
        );
        return;
    }
    let result = output(&status.output)
        .and_then(|output| completed(ctx, held, &mut active, output));
    if let Err((error, message)) = result {
        failed(ctx, held, error, &message);
    }
}

fn refused(
    ctx: &dyn Calls,
    held: &mut Served,
    active: &Active,
    error: Error,
    why: &str,
) {
    if active.generation == held.generation
        && active.options_version == held.options_version
    {
        failed(ctx, held, error, why);
    }
}

fn output(bytes: &[u8]) -> Result<analysis::Output, (Error, String)> {
    if !reovim_kernel_interface::value::fits(bytes, &analysis::Output::ty()) {
        return Err((Error::Invalid, "invalid producer reply".into()));
    }
    decode(bytes)
        .map_err(|error| (error, "cannot decode producer reply".into()))
}

fn completed(
    ctx: &dyn Calls,
    held: &mut Served,
    active: &mut Active,
    output: analysis::Output,
) -> Result<(), (Error, String)> {
    if generation(ctx, held.draft)
        .map_err(|error| (error, "draft closed during analysis".into()))?
        != active.generation
    {
        return Ok(());
    }
    let paths: Vec<_> =
        active.input.files.iter().map(|f| f.path.clone()).collect();
    let expected: Vec<_> = active
        .input
        .files
        .iter()
        .map(|f| Some((f.source, f.version)))
        .collect();
    if crate::input::keys(ctx, &paths) != expected {
        return Ok(());
    }
    if !output.error.is_empty() {
        return Err((Error::Invalid, output.error));
    }
    if !output.needed.is_empty() {
        return continued(ctx, held, active, output.needed);
    }
    installed(held, active, output)?;
    Ok(())
}

fn continued(
    ctx: &dyn Calls,
    held: &mut Served,
    active: &mut Active,
    needed: Vec<String>,
) -> Result<(), (Error, String)> {
    if active.rounds >= 8 {
        return Err((
            Error::Invalid,
            "analysis input cycle or depth exceeds 8 rounds".into(),
        ));
    }
    for path in needed {
        fetched(ctx, held, &path)?;
    }
    active.input.files = held.files.values().cloned().collect();
    let handle = started(ctx, held.producer.name, &active.input)
        .map_err(|error| (error, "cannot continue analysis".into()))?;
    held.active = Some(Active {
        handle,
        generation: active.generation,
        options_version: active.options_version,
        input: active.input.clone(),
        rounds: active.rounds + 1,
    });
    Ok(())
}

fn fetched(
    ctx: &dyn Calls,
    held: &mut Served,
    path: &str,
) -> Result<(), (Error, String)> {
    if !path.starts_with('/') {
        return Err((
            Error::Invalid,
            "producer requested a relative resource".into(),
        ));
    }
    let present = held.files.get(path).map_or(0, |file| file.text.len());
    let used: usize = held.files.values().map(|file| file.text.len()).sum();
    if held.files.len() == 64 && !held.files.contains_key(path) {
        return Err((Error::NoSpace, "analysis inputs exceed 64 files".into()));
    }
    let limit = INPUT_BYTES.saturating_sub(used.saturating_sub(present));
    let file = crate::input::file(ctx, path, held.files.get(path), limit)
        .map_err(|error| (error, format!("cannot read {path}: {error:?}")))?;
    held.files.insert(path.into(), file);
    held.observed =
        held.files.values().map(|f| Some((f.source, f.version))).collect();
    Ok(())
}

fn installed(
    held: &mut Served,
    active: &Active,
    output: analysis::Output,
) -> Result<(), (Error, String)> {
    if output
        .records
        .iter()
        .any(|record| !valid(record, &active.input.text, held.producer.name))
    {
        return Err((
            Error::Invalid,
            "invalid diagnostic source, span or severity".into(),
        ));
    }
    let snapshot =
        Snapshot { version: active.generation, records: output.records };
    let used: Vec<_> = active
        .input
        .files
        .iter()
        .filter(|file| output.used.contains(&file.path))
        .collect();
    let paths = used.iter().map(|f| f.path.clone()).collect();
    let keys = used.iter().map(|f| Some((f.source, f.version))).collect();
    held.installed = Some(Installed {
        snapshot,
        options_version: active.options_version,
        text: active.input.text.clone(),
        paths,
        keys,
    });
    held.failure = None;
    held.unpublished = true;
    held.files.retain(|path, _| output.used.contains(path));
    held.observed =
        held.files.values().map(|f| Some((f.source, f.version))).collect();
    if output.accepted {
        held.previous.clone_from(&active.input.options);
        held.previous_files = active
            .input
            .files
            .iter()
            .filter(|file| output.used.contains(&file.path))
            .cloned()
            .collect();
    }
    Ok(())
}

pub fn valid(
    record: &reovim_client_api::diagnostics::Diagnostic,
    text: &str,
    producer: &str,
) -> bool {
    let Ok(from) = usize::try_from(record.from) else { return false };
    let Ok(to) = usize::try_from(record.to) else { return false };
    record.source == producer
        && (1..=4).contains(&record.severity)
        && text.get(from..to).is_some()
        && record.related.iter().all(|related| related.from <= related.to)
}

fn failed(ctx: &dyn Calls, held: &mut Served, error: Error, message: &str) {
    held.pending = false;
    failure(ctx, held, FailureKind::Check, error, message);
}

pub fn failure(
    ctx: &dyn Calls,
    held: &mut Served,
    kind: FailureKind,
    error: Error,
    message: &str,
) {
    let mut report = format!(
        "version: {}\nerror: {} ({error:?})\n",
        held.generation,
        text::escaped(message)
    );
    if let Some(previous) = &held.published {
        report.push_str("previous snapshot:\n");
        report.push_str(&previous.rendered);
    }
    let failure = Failure { kind, error, report };
    if held.failure.as_ref() == Some(&failure) {
        return;
    }
    held.failure = Some(failure);
    changed(ctx, held);
}

pub fn changed(ctx: &dyn Calls, held: &Served) {
    let _ = ctx.changed(held.node, Kind::Modify);
    let _ = ctx.changed(held.looks, Kind::Modify);
}
