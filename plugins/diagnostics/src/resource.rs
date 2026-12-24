use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

use reovim_client_api::{diagnostics, draft, looks};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
    part,
};
use reovim_sdk::{cell, decode, encode, ops, sgr, walk::ROOT};

use crate::{Diagnostics, Served};

impl Module for Diagnostics {
    fn start(&self, _: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.home.set(home).map_err(|_| Error::Invalid)
    }
}

impl Diagnostics {
    pub(crate) fn came(
        &self,
        ctx: &dyn Calls,
        name: &str,
        now: u64,
    ) -> Result<Rd, Error> {
        let draft =
            cell::resolve(ctx, ROOT, &format!("/self/dev/buffers/{name}"))?;
        if let Some(node) = self.node(draft) {
            return Ok(node);
        }
        let source =
            decode(&ops::bytes(ctx, ops::lookup(ctx, draft, "source")?)?)?;
        if self.others.borrow().get(&draft) == Some(&source) {
            return Err(Error::Unsupported);
        }
        let path = ops::where_is(ctx, source)?;
        let producer = self.producers.iter().find(|p| path.ends_with(p.suffix));
        let Some(&producer) = producer else {
            self.others.borrow_mut().insert(draft, source);
            return Err(Error::Unsupported);
        };
        let home = *self.home.get().ok_or(Error::Gone)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        let installed = self.install(ctx, node, draft, path, producer, now);
        if let Err(error) = installed {
            let _ = ctx.unregister(node);
            return Err(error);
        }
        Ok(node)
    }

    fn node(&self, draft: Rd) -> Option<Rd> {
        self.served.borrow().iter().find(|s| s.draft == draft).map(|s| s.node)
    }

    fn install(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        draft: Rd,
        path: String,
        producer: crate::Producer,
        now: u64,
    ) -> Result<(), Error> {
        ctx.report(
            node,
            Flags::READ.union(Flags::CONTAINER),
            &[diagnostics::decl()],
        )?;
        let looks = ctx.register(DriverId(0), node, Some("looks"))?;
        ctx.report(looks, Flags::READ, &[looks::decl()])?;
        let generation = generation(ctx, draft)?;
        self.served.borrow_mut().push(Served {
            node,
            looks,
            draft,
            path,
            producer,
            generation,
            options_version: 0,
            observed: Vec::new(),
            options: String::new(),
            due: now.saturating_add(150_000_000),
            pending: true,
            active: None,
            installed: None,
            published: None,
            unpublished: false,
            failure: None,
            files: BTreeMap::new(),
            previous: String::new(),
            previous_files: Vec::new(),
        });
        Ok(())
    }

    fn current(&self, ctx: &dyn Calls, node: Rd) -> Result<(), Error> {
        let (
            draft,
            expected,
            options,
            version,
            dependencies,
            options_current,
            inputs,
            unpublished,
        ) = {
            let served = self.served.borrow();
            let held = served
                .iter()
                .find(|s| s.node == node || s.looks == node)
                .ok_or(Error::Gone)?;
            let computed = held.installed.as_ref().map(|i| i.options_version);
            let options_current = held.failure.is_some()
                || computed.is_none_or(|v| v == held.options_version);
            let dependencies = held
                .installed
                .as_ref()
                .filter(|_| held.failure.is_none())
                .map(|s| (s.paths.clone(), s.keys.clone()));
            (
                held.draft,
                held.generation,
                held.producer.options,
                held.options_version,
                dependencies,
                options_current,
                held.published
                    .as_ref()
                    .filter(|_| held.failure.is_none())
                    .map_or_else(Vec::new, |p| p.inputs.clone()),
                held.unpublished && held.failure.is_none(),
            )
        };
        if generation(ctx, draft)? != expected {
            return Err(Error::Busy);
        }
        let config = cell::resolve(ctx, ROOT, options)?;
        if ops::info(ctx, config)?.mtime != version {
            return Err(Error::Busy);
        }
        if !options_current || unpublished {
            return Err(Error::Busy);
        }
        let sources_current = inputs.iter().all(|(rd, stamp)| {
            ops::info(ctx, *rd).is_ok_and(|info| info.mtime == *stamp)
        });
        if !sources_current {
            return Err(Error::Busy);
        }
        if let Some((paths, expected)) = dependencies
            && crate::input::keys(ctx, &paths) != expected
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

pub fn generation(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    decode(&ops::call(
        ctx,
        rd,
        draft::hash(),
        &draft::decl().methods[3],
        encode(&()),
    )?)
}

impl diagnostics::Api for Diagnostics {
    fn snapshot(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<diagnostics::Snapshot, Error> {
        self.current(ctx, rd)?;
        let held = self.served.borrow();
        let held = held.iter().find(|s| s.node == rd).ok_or(Error::Gone)?;
        if let Some(failure) = &held.failure {
            return Err(failure.error);
        }
        let published = held.published.as_ref().ok_or(Error::Busy)?;
        if published.snapshot.version != held.generation {
            return Err(Error::Busy);
        }
        Ok(published.snapshot.clone())
    }
}

impl Driver for Diagnostics {
    fn lookup(&self, ctx: &dyn Calls, _: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            return Reply::err(Error::Unsupported);
        }
        let now = cell::resolve(ctx, ROOT, "/self/dev/clock")
            .and_then(|rd| decode(&ops::bytes(ctx, rd)?));
        match now {
            Ok(now) => self.came(ctx, name, now).into(),
            Err(error) => Reply::err(error),
        }
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.reading(ctx, Rd(h), at, len).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == diagnostics::hash() {
            return diagnostics::dispatch(self, ctx, Rd(h), method, input)
                .into();
        }
        if api == looks::hash() {
            return looks::dispatch(self, ctx, Rd(h), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl Diagnostics {
    fn reading(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        self.current(ctx, rd)?;
        let held = self.served.borrow();
        let held = held.iter().find(|s| s.node == rd).ok_or(Error::Gone)?;
        if let Some(failure) = &held.failure {
            return Ok(part(failure.report.as_bytes(), at, len));
        }
        let published = held.published.as_ref().ok_or(Error::Busy)?;
        if published.snapshot.version != held.generation {
            return Err(Error::Busy);
        }
        Ok(part(published.rendered.as_bytes(), at, len))
    }
}

impl looks::Api for Diagnostics {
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
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        Ok(Vec::new())
    }

    fn runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: looks::Range,
    ) -> Result<looks::Runs, Error> {
        if self.current(ctx, rd).is_err() {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        }
        let served = self.served.borrow();
        let held = served.iter().find(|s| s.looks == rd).ok_or(Error::Gone)?;
        if held.failure.is_some() {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        }
        let Some(installed) = &held.installed else {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        };
        if installed.snapshot.version != held.generation {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        }
        let Some(published) = &held.published else {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        };
        if published.snapshot.version != held.generation {
            return Ok(looks::Runs { items: Vec::new(), settled: true });
        }
        let items = published
            .snapshot
            .records
            .iter()
            .filter_map(|record| decoration(record, &installed.text, &range))
            .collect();
        Ok(looks::Runs { items, settled: true })
    }
}

fn decoration(
    record: &diagnostics::Diagnostic,
    text: &str,
    range: &looks::Range,
) -> Option<looks::Look> {
    let from = record.from;
    let mut to = record.to;
    if from == to {
        let at = usize::try_from(from).ok()?;
        to += text.get(at..)?.chars().next()?.len_utf8() as u64;
    }
    if from >= range.to || to <= range.from {
        return None;
    }
    let style = match record.severity {
        1 => sgr::DIAGNOSTIC_ERROR,
        2 => sgr::DIAGNOSTIC_WARNING,
        3 => sgr::DIAGNOSTIC_INFORMATION,
        _ => sgr::DIAGNOSTIC_HINT,
    };
    Some(looks::Look {
        until: 0,
        from,
        to,
        style,
        priority: 105 - u64::from(record.severity),
    })
}
