//! Vim owns source values; picker callbacks only queue ordinary actions.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::chrome::{pick_owner, picker};
use reovim_client_api::{NONE, exec};
use reovim_client_region::bufferlist;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim::bins::{pick_source, picked};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

use crate::Editor;

#[derive(Default)]
pub struct Picking {
    pub(super) choices: BTreeMap<u64, Choice>,
    pending: Option<Choice>,
    opening: Option<String>,
    pub(super) active: bool,
    pub(super) epoch: u64,
    job: Option<FileJob>,
}

struct FileJob {
    epoch: u64,
    root: Rd,
    clock: Rd,
    from: String,
    first: u64,
    due: u64,
    fresh: bool,
}

const LOAD_DELAY: u64 = 20_000_000;

pub enum Choice {
    File { root: Rd, path: String },
    Buffer(Rd),
    Command(String),
    Match(crate::grepping::Location),
}

impl Editor {
    pub(super) fn pick_command(
        &self,
        ctx: &dyn Calls,
        args: picked::Args,
    ) -> Result<String, Error> {
        let active = self.picking.borrow().active;
        if active && !picker_open(ctx)? {
            self.grepping.borrow_mut().stop();
            *self.picking.borrow_mut() = Picking::default();
        }
        if !matches!(
            args.source.as_str(),
            "files" | "" | "buffers" | "commands" | "grep"
        ) {
            self.fails("E: pick expects files, buffers, commands or grep");
            return Ok(self.message());
        }
        let mut picking = self.picking.borrow_mut();
        if picking.active || picking.opening.is_some() {
            return Err(Error::Busy);
        }
        picking.opening = Some(args.source);
        Ok(String::new())
    }

    fn pick_open(
        &self,
        mut ctx: &dyn Calls,
        source: &str,
    ) -> Result<(), Error> {
        if matches!(source, "files" | "") {
            return self.pick_files(ctx);
        }
        if source == "grep" {
            return self.grep_open(ctx);
        }
        let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
        let (prompt, entries, choices) = match source {
            "buffers" => self.pick_buffers(ctx)?,
            "commands" => pick_commands(ctx)?,
            _ => return Err(Error::Invalid),
        };
        self.picking.borrow_mut().choices = choices;
        let h = ctx.open(door, Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).items(picker::Items {
            owner: self.stay()?.cells.pick,
            prompt: prompt.into(),
            items: entries,
        });
        ops::close(ctx, h)?;
        let epoch = result.inspect_err(|_| {
            self.picking.borrow_mut().choices.clear();
        })?;
        let mut picking = self.picking.borrow_mut();
        picking.epoch = epoch;
        picking.active = true;
        Ok(())
    }

    fn pick_files(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let root = self.cwd.get().unwrap_or(ROOT);
        if !ops::info(ctx, root)?.apis.contains(&reovim_fs_api::scan::hash()) {
            return Err(Error::Unsupported);
        }
        let clock = cell::resolve(ctx, ROOT, "/self/dev/clock")?;
        let due = clock_at(ctx, clock)?.saturating_add(LOAD_DELAY);
        let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
        let h = ctx.open(door, Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).start(picker::Start {
            owner: self.stay()?.cells.pick,
            prompt: "Files> ".into(),
            live: false,
        });
        ops::close(ctx, h)?;
        let epoch = result?;
        let mut picking = self.picking.borrow_mut();
        picking.active = true;
        picking.epoch = epoch;
        picking.job = Some(FileJob {
            epoch,
            root,
            clock,
            from: String::new(),
            first: 0,
            due,
            fresh: true,
        });
        Ok(())
    }

    pub(super) fn fill_picker(&self, ctx: &dyn Calls) {
        let job = self.picking.borrow_mut().job.take();
        let Some(mut job) = job else { return };
        let result = self.fill_page(ctx, &mut job);
        let current = self.file_job_current(job.epoch);
        if matches!(result, Ok(false)) && current {
            self.picking.borrow_mut().job = Some(job);
        }
        if let Err(error) = result
            && current
        {
            self.abort_picker(ctx, error);
        }
    }

    fn file_job_current(&self, epoch: u64) -> bool {
        let picking = self.picking.borrow();
        picking.active && picking.epoch == epoch
    }

    fn fill_page(
        &self,
        mut ctx: &dyn Calls,
        job: &mut FileJob,
    ) -> Result<bool, Error> {
        if job.fresh {
            job.fresh = false;
            job.due = clock_at(ctx, job.clock)?.saturating_add(LOAD_DELAY);
            return Ok(false);
        }
        if clock_at(ctx, job.clock)? < job.due {
            return Ok(false);
        }
        let owner = self.stay()?.cells.pick;
        let h = ctx.open(owner, Rights::READ)?;
        let result = pick_source::Call(&mut ctx, h).files(pick_source::Files {
            root: job.root,
            from: job.from.clone(),
            first: job.first,
        });
        ops::close(ctx, h)?;
        let page = result?;
        if !self.file_job_current(job.epoch) {
            return Ok(true);
        }
        let done = page.next.is_empty();
        let choices = page.items.iter().map(|item| {
            (item.id, Choice::File { root: job.root, path: item.text.clone() })
        });
        self.picking.borrow_mut().choices.extend(choices);
        job.first += page.items.len() as u64;
        job.from = page.next;
        let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
        let h = ctx.open(door, Rights::WRITE)?;
        let result = picker::Call(&mut ctx, h).append(picker::Batch {
            owner,
            epoch: job.epoch,
            items: page.items,
            done,
            status: String::new(),
        });
        ops::close(ctx, h)?;
        result?;
        job.due = clock_at(ctx, job.clock)?.saturating_add(LOAD_DELAY);
        Ok(done)
    }

    fn abort_picker(&self, mut ctx: &dyn Calls, error: Error) {
        let epoch = self.picking.borrow().epoch;
        let mut result = || {
            let door = cell::resolve(ctx, ROOT, "/self/picker/open")?;
            let h = ctx.open(door, Rights::WRITE)?;
            let result = picker::Call(&mut ctx, h).cancel(picker::Cancel {
                owner: self.stay()?.cells.pick,
                epoch,
            });
            ops::close(ctx, h)?;
            result
        };
        let _ = result();
        *self.picking.borrow_mut() = Picking::default();
        self.grepping.borrow_mut().stop();
        self.fails(&format!("E: picker source refused: {error:?}"));
    }

    fn pick_buffers(&self, ctx: &dyn Calls) -> Result<Source, Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let active = self.vim.borrow().buffer().unwrap_or(NONE);
        let ask = self.stay()?.surface.region()?.ask(ctx)?;
        let drafts = ops::children(ctx, list)?;
        self.draft_names.borrow_mut().retain(|rd, _| drafts.contains(rd));
        buffer_source(ctx, drafts, active, &ask)
    }

    pub(super) fn picked(&self, ctx: &dyn Calls) {
        let opening = self.picking.borrow_mut().opening.take();
        if let Some(source) = opening
            && let Err(error) = self.pick_open(ctx, &source)
        {
            self.picking.borrow_mut().choices.clear();
            self.fails(&format!("E: picker open refused: {error:?}"));
        }
        let action = self.picking.borrow_mut().pending.take();
        let result = match action {
            None => return,
            Some(Choice::File { root, path }) => {
                self.pick_file(ctx, root, &path)
            }
            Some(Choice::Buffer(draft)) => self.pick_buffer(ctx, draft),
            Some(Choice::Command(name)) => self.pick_run(ctx, &name),
            Some(Choice::Match(location)) => self.grep_choose(ctx, &location),
        };
        if let Err(error) = result {
            self.fails(&format!("E: picker choice refused: {error:?}"));
        }
    }

    fn pick_file(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        path: &str,
    ) -> Result<(), Error> {
        let rd = cell::resolve(ctx, root, path)?;
        if ops::info(ctx, rd)?
            .flags
            .contains(reovim_kernel_interface::Flags::CONTAINER)
        {
            return Err(Error::Invalid);
        }
        self.shown(ctx, rd, "", false, "", "").map(drop)
    }

    fn pick_buffer(&self, ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        if !ops::children(ctx, list)?.contains(&draft) {
            return Err(Error::Gone);
        }
        let active = self.vim.borrow().buffer().unwrap_or(NONE);
        let ask = self.stay()?.surface.region()?.ask(ctx)?;
        let entry = bufferlist::entry(ctx, draft, active, &ask)?
            .ok_or(Error::Invalid)?;
        if draft == active {
            return Ok(());
        }
        let name =
            self.draft_names.borrow().get(&draft).cloned().unwrap_or_default();
        let target = entry.source.unwrap_or(NONE);
        if self.shown(ctx, target, "vim", true, &name, "")? {
            self.returning.set(Some(draft));
        }
        Ok(())
    }

    fn pick_run(&self, ctx: &dyn Calls, name: &str) -> Result<(), Error> {
        let command = metadata(ctx)?
            .into_iter()
            .find(|command| command.name == name)
            .ok_or(Error::Gone)?;
        if command.form.contains('<') {
            self.vim.borrow_mut().command_prompt(format!("{name} "));
            return Ok(());
        }
        self.line(ctx, name)
    }
}

type Source = (&'static str, Vec<picker::Item>, BTreeMap<u64, Choice>);

impl pick_owner::Api for Editor {
    fn choose(
        &self,
        _: &dyn Calls,
        _: Rd,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        let mut picking = self.picking.borrow_mut();
        if choice.epoch != picking.epoch {
            return Ok(());
        }
        let action =
            picking.choices.remove(&choice.id).ok_or(Error::Invalid)?;
        picking.choices.clear();
        picking.active = false;
        picking.job = None;
        picking.pending = Some(action);
        self.grepping.borrow_mut().stop();
        Ok(())
    }

    fn cancel(&self, _: &dyn Calls, _: Rd, epoch: u64) -> Result<(), Error> {
        if epoch != self.picking.borrow().epoch {
            return Ok(());
        }
        *self.picking.borrow_mut() = Picking::default();
        self.grepping.borrow_mut().stop();
        Ok(())
    }
    fn query(
        &self,
        _: &dyn Calls,
        _: Rd,
        query: pick_owner::Query,
    ) -> Result<(), Error> {
        let epoch = query.epoch;
        if !self.grepping.borrow_mut().query(query) {
            return Err(Error::Unsupported);
        }
        let mut picking = self.picking.borrow_mut();
        picking.epoch = epoch;
        picking.choices.clear();
        Ok(())
    }
    fn preview(
        &self,
        _: &dyn Calls,
        _: Rd,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        self.grepping.borrow_mut().preview(choice);
        Ok(())
    }
}

impl pick_source::Api for Editor {
    fn files(
        &self,
        mut ctx: &dyn Calls,
        _: Rd,
        args: pick_source::Files,
    ) -> Result<pick_source::Page, Error> {
        let h = ctx.open(args.root, Rights::READ)?;
        let result = reovim_fs_api::scan::Call(&mut ctx, h).scan(
            reovim_fs_api::scan::Scan { root: args.root, from: args.from },
        );
        ops::close(ctx, h)?;
        let page = result?;
        if args.first > 16_384 || args.first + page.paths.len() as u64 > 16_384
        {
            return Err(Error::NoSpace);
        }
        let items = page
            .paths
            .into_iter()
            .enumerate()
            .map(|(index, text)| picker::Item {
                id: args.first + index as u64,
                text,
                doc: String::new(),
            })
            .collect();
        Ok(pick_source::Page { items, next: page.next })
    }
}

fn picker_open(ctx: &dyn Calls) -> Result<bool, Error> {
    let read = || {
        let rd = cell::resolve(ctx, ROOT, "/self/picker/view")?;
        let view: reovim_client_api::window::View =
            decode(&ops::bytes(ctx, rd)?)?;
        Ok(view.over != NONE)
    };
    match read() {
        Err(Error::Invalid | Error::Gone | Error::Closed) => Ok(false),
        result => result,
    }
}

fn clock_at(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    decode(&ops::bytes(ctx, rd)?)
}

fn push(
    entries: &mut Vec<picker::Item>,
    bytes: &mut usize,
    id: u64,
    text: String,
    doc: String,
) -> Result<(), Error> {
    if entries.len() == 16_384 || text.len() > 1024 || doc.len() > 4096 {
        return Err(Error::NoSpace);
    }
    let next = *bytes + 16 + text.len() + doc.len();
    if next > 16 * 1024 * 1024 {
        return Err(Error::NoSpace);
    }
    *bytes = next;
    entries.push(picker::Item { id, text, doc });
    Ok(())
}

pub fn metadata(mut ctx: &dyn Calls) -> Result<Vec<exec::Command>, Error> {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let h = ctx.open(rd, Rights::WRITE)?;
    let result = exec::Call(&mut ctx, h).metadata("/self/vim".into());
    ops::close(ctx, h)?;
    let output = result?;
    let result = ops::bytes(ctx, output)
        .and_then(|bytes| decode::<exec::Metadata>(&bytes));
    result.map(|metadata| metadata.commands)
}

fn pick_commands(ctx: &dyn Calls) -> Result<Source, Error> {
    let mut entries = Vec::new();
    let mut bytes = 4;
    let mut choices = BTreeMap::new();
    for (index, command) in metadata(ctx)?.into_iter().enumerate() {
        let id = index as u64;
        push(&mut entries, &mut bytes, id, command.name.clone(), command.doc)?;
        choices.insert(id, Choice::Command(command.name));
    }
    Ok(("Commands> ", entries, choices))
}

fn buffer_source(
    ctx: &dyn Calls,
    drafts: Vec<Rd>,
    active: Rd,
    ask: &reovim_client_api::open::Ask,
) -> Result<Source, Error> {
    let mut entries = Vec::new();
    let mut bytes = 4;
    let mut choices = BTreeMap::new();
    for draft in drafts {
        let Some(entry) = bufferlist::entry(ctx, draft, active, ask)? else {
            continue;
        };
        push(&mut entries, &mut bytes, draft.0, entry.name, String::new())?;
        choices.insert(draft.0, Choice::Buffer(draft));
    }
    Ok(("Buffers> ", entries, choices))
}
