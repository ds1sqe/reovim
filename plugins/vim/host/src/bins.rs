//! Private typed effect bodies behind Vim's declared command providers.
//!
//! The host fills range/bang from env; each body reuses the editor's
//! existing effect and validation paths.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_plugin_vim::bins::{
    GROUP, bang, bound, canonical, counted, each, file, lines, located,
    numbered, opened, option, picked, plain, point, scheme, sought, subst,
    tab_count, tab_target,
};
use reovim_plugin_vim::{Effect, Kind, Quit, Register, Switch, Vim, asked};

use crate::{E140, Editor, named};

/// One call on a name of Vim's: the rd it came in on is a full name or
/// one of its abbreviations, [`canonical`] reading either back to the
/// one the api the Kernel checked reports, an rd here reporting one
/// declaration and no other, so the rd alone is read.
///
/// # Errors
/// `Unsupported` for an rd none of the names stands at or a number
/// no shape declares, else what the run says.
pub fn dispatch(
    vim: &Editor,
    ctx: &dyn Calls,
    rd: Rd,
    input: &[u8],
) -> Result<String, Error> {
    match canonical(&named(ctx, rd)?) {
        "ExplorerToggle" | "WindowMode" | "cquit" | "nohlsearch"
        | "buffers" | "jumps" | "messages" | "bnext" | "bprevious"
        | "cancel" | "options" | "checktime" => {
            vim.plain(ctx, rd, reovim_sdk::decode(input)?)
        }
        "quit" | "cli" | "qall" | "wall" | "wqall" | "xall" => {
            vim.bang(ctx, rd, &reovim_sdk::decode(input)?)
        }
        "write" | "update" => vim.file(ctx, rd, reovim_sdk::decode(input)?),
        "tabnew" => vim.tab_new_command(ctx, reovim_sdk::decode(input)?),
        "tabclose" | "tabonly" => {
            vim.tab_target_command(ctx, rd, reovim_sdk::decode(input)?)
        }
        "tabnext" | "tabprevious" | "tabmove" => {
            vim.tab_count_command(ctx, rd, reovim_sdk::decode(input)?)
        }
        "split" | "vsplit" | "new" | "vnew" => {
            vim.split_command(ctx, rd, reovim_sdk::decode(input)?)
        }
        "close" | "hide" | "only" => {
            vim.close_command(ctx, rd, &reovim_sdk::decode(input)?)
        }
        "edit" | "explore" | "wq" | "xit" | "exit" => {
            vim.opened(ctx, rd, reovim_sdk::decode(input)?)
        }
        "substitute" => vim.subst(ctx, rd, reovim_sdk::decode(input)?),
        "set" => vim.option(ctx, rd, &reovim_sdk::decode(input)?),
        "colorscheme" => vim.colorscheme(ctx, &reovim_sdk::decode(input)?),
        "delete" => vim.lines(ctx, rd, reovim_sdk::decode(input)?),
        "buffer" | "bdelete" => {
            vim.numbered(ctx, rd, reovim_sdk::decode(input)?)
        }
        "bind" => vim.bound(ctx, rd, reovim_sdk::decode(input)?),
        "point" => vim.point(ctx, rd, reovim_sdk::decode(input)?),
        "goto" => vim.goto_command(ctx, rd, reovim_sdk::decode(input)?),
        "search" => vim.search_command(ctx, rd, reovim_sdk::decode(input)?),
        "pick" => vim.pick_command(ctx, reovim_sdk::decode(input)?),
        "sg" => {
            let _: plain::Args = reovim_sdk::decode(input)?;
            vim.pick_command(ctx, picked::Args { source: "grep".into() })
        }
        "mount" => {
            let args: reovim_plugin_vim::bins::mounted::Args =
                reovim_sdk::decode(input)?;
            vim.or_lost(ctx, vim.mount(ctx, &args.name))
        }
        "umount" => vim.or_lost(ctx, vim.umount(ctx)),
        _ => Err(Error::Unsupported),
    }
}

impl Editor {
    /// `:wq` and `:x` write and leave, `:cq` leaves with 1 so the
    /// caller uses nothing, and `:noh` stops marking the last search.
    fn plain(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        _: plain::Args,
    ) -> Result<String, Error> {
        match canonical(&named(ctx, rd)?) {
            "ExplorerToggle" => self.toggle_directory(ctx),
            "WindowMode" => self.did(ctx, Vim::enter_window_mode),
            "nohlsearch" => self.did(ctx, Vim::nohlsearch),
            "cancel" => self.cancel_write(ctx),
            "checktime" => self.checktime(ctx),
            "options" => {
                self.show_output(
                    ":options",
                    String::new(),
                    crate::output::ListingKind::Options,
                )?;
                Ok(String::new())
            }
            "jumps" => self.jump_output(ctx),
            "buffers" => self.did(ctx, |_| Effect::List),
            "messages" => {
                let rd = reovim_sdk::cell::resolve(
                    ctx,
                    reovim_sdk::walk::ROOT,
                    "/self/notifications/history",
                )?;
                String::from_utf8(reovim_sdk::ops::bytes(ctx, rd)?)
                    .map_err(|_| Error::Invalid)
            }
            "bnext" => self.did(ctx, |_| Effect::Switch(Switch::Next)),
            "bprevious" => self.did(ctx, |_| Effect::Switch(Switch::Previous)),
            name => self.quit_command(ctx, name, false),
        }
    }

    fn cancel_write(&self, mut ctx: &dyn Calls) -> Result<String, Error> {
        let Ok(h) = self.handle() else {
            return Ok(String::from("no pending write"));
        };
        let mut call = reovim_client_api::draft::Call(&mut ctx, h);
        if !call.status()?.pending {
            return Ok(String::from("no pending write"));
        }
        call.cancel()?;
        Ok(String::from("write cancellation requested"))
    }
}

impl Editor {
    /// `:q[!]`, refused with E37 while the draft is unsaved unless the
    /// bang says otherwise, and `:cli[!]`, the shell in this region.
    fn bang(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: &bang::Args,
    ) -> Result<String, Error> {
        let bang = args.bang;
        let effect = match canonical(&named(ctx, rd)?) {
            "wall" => Effect::SaveAll(bang),
            "cli" => Effect::Cli(bang),
            name => return self.quit_command(ctx, name, bang),
        };
        self.did(ctx, |_| effect)
    }

    fn quit_command(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<String, Error> {
        let how = Quit::command(name, bang).ok_or(Error::Unsupported)?;
        self.did(ctx, |_| Effect::Quit(how))
    }
}

impl Editor {
    /// `:[range]w[!] [PATH]`. The path is the rest of the line by its
    /// declaration, so `:w my file` is one name, and it is resolved
    /// where the editor stands.
    ///
    /// An address makes this another door (`wrote`, below); it is
    /// resolved ahead of `did`, as `point`'s is, a write of its own
    /// being the host's call and the message it leaves this run's own
    /// to print.
    fn file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: file::Args,
    ) -> Result<String, Error> {
        let file::Args { bang, address, path } = args;
        if !self.repl_writable() {
            return Ok(self.message());
        }
        let lines = match addressed(&self.vim, &address) {
            Ok(lines) => lines,
            Err(text) => return Ok(text),
        };
        let update = canonical(&named(ctx, rd)?) == "update";
        let writes = if update { self.outdated(ctx) } else { Ok(true) };
        if let Err(error) = writes {
            let name = path.strip_prefix(">>").unwrap_or(&path).trim_start();
            self.tell_silent_lines(ctx, name, Err(error))?;
            return Ok(self.vim.borrow_mut().saying());
        }
        if writes == Ok(false) {
            return Ok(String::new());
        }
        if let Some(name) = path.strip_prefix(">>") {
            let name = name.trim_start();
            let tried = self.append(ctx, lines, name, bang);
            self.tell_silent_lines(ctx, name, tried)?;
            return Ok(self.vim.borrow_mut().saying());
        }
        if let Some(lines) = lines {
            return wrote(self, ctx, lines, &path, bang);
        }
        let effect = if path.is_empty() {
            Effect::Save(bang)
        } else {
            Effect::SaveAs(path, bang)
        };
        self.did(ctx, |_| effect)
    }
}

impl Editor {
    /// `:e[!] [PATH]` and `:exp[lore][!] [DIR]`. The path is the rest
    /// of the line, as nvim reads it. Neither declares an `address`,
    /// so a range on either never reaches here at all: the shell
    /// Misses on the flag and `ran` words it E481, which is nvim's.
    fn opened(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: opened::Args,
    ) -> Result<String, Error> {
        let opened::Args { bang, path } = args;
        let held = !path.is_empty();
        let effect = match canonical(&named(ctx, rd)?) {
            name @ ("wq" | "xit" | "exit") => {
                Effect::WriteQuit { path, bang, only_changed: name != "wq" }
            }
            "edit" if held => Effect::Open(asked(path, bang)),
            "edit" => Effect::Reload(bang),
            "explore" => Effect::Explore(asked(path, bang)),
            _ => return Err(Error::Unsupported),
        };
        self.did(ctx, |_| effect)
    }
}

/// `write` run with an address on it, as nvim 0.12.5 answers one:
/// `:{range}w PATH` writes the lines the address named, and nothing
/// else, to PATH; a partial draft over the draft's own file, named or
/// not, is `E140` without a bang and a write with one.
///
/// Nothing here publishes the draft or sends it an edit, so its
/// source and its modified flag stand as they were: nvim's
/// `:2,3w out` leaves an unsaved draft unsaved.
fn wrote(
    editor: &Editor,
    ctx: &dyn Calls,
    lines: (usize, usize),
    path: &str,
    bang: bool,
) -> Result<String, Error> {
    let text = editor.vim.borrow().text_of(lines);
    // nvim's E140 is about a partial draft over *the draft's own
    // file*, which a name reaches as well as an empty one; another
    // file that is there already is E13, and the bang is the whole of
    // the difference.
    if bang && path.is_empty() {
        let tried = editor.lines_over(ctx, bang, text);
        editor.tell_silent_lines(ctx, path, tried)?;
    } else if path.is_empty() {
        editor.fails(E140);
    } else if let Some(path) = editor.written_here(ctx, path) {
        let tried = editor.lines_to(ctx, &path, bang, text);
        editor.tell_silent_lines(ctx, &path, tried)?;
    }
    let said = editor.vim.borrow_mut().saying();
    Ok(said)
}

impl Editor {
    fn numbered(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: numbered::Args,
    ) -> Result<String, Error> {
        let effect = match canonical(&named(ctx, rd)?) {
            "buffer" => Effect::Switch(Switch::Named(args.name)),
            "bdelete" => Effect::Close(args.name, args.bang),
            _ => return Err(Error::Unsupported),
        };
        self.did(ctx, |_| effect)
    }
}

impl Editor {
    /// `:bind [KEYS] [LINE]`: KEYS run LINE, and KEYS with no LINE
    /// takes the binding away. There is no `unbind`.
    fn bound(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: bound::Args,
    ) -> Result<String, Error> {
        let bound::Args { keys, line, doc, conditions } = args;
        if keys == GROUP && !conditions.is_empty() {
            return Ok("E474: A group cannot use -in".into());
        }
        if keys == GROUP {
            return self.did(ctx, |vim| vim.name_group(&line, &doc));
        }
        let message = self
            .did(ctx, |vim| vim.bind_when(&keys, &line, &doc, &conditions))?;
        if message.is_empty() {
            self.check_facts(ctx, &conditions)?;
        }
        Ok(message)
    }
}

impl Editor {
    /// Resolve the address before writing either copy destination. A
    /// clipboard failure leaves the reference available for a local put.
    fn point(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: point::Args,
    ) -> Result<String, Error> {
        let point::Args { address, col, relative, yank, text, host } = args;
        let range = match addressed(&self.vim, &address) {
            Ok(range) => range,
            Err(text) => return Ok(text),
        };
        let host = self.host_in_front(host);
        let host = host.as_deref();
        if let Some(paths) = self.directory_paths(ctx, range)? {
            let paths: Vec<_> =
                paths.lines().map(|path| with_host(host, path)).collect();
            let visual = address == "'<,'>";
            return self.directory_point(ctx, paths.join("\n"), yank, visual);
        }
        // Another host does not know where this editor stands.
        let relative =
            host.is_none() && (relative || self.sets("pointrelative"));
        let text = text || (range.is_some() && self.sets("pointtext"));
        let Some(path) = self.wherever(ctx, relative)? else {
            self.fails(crate::E32);
            return Ok(crate::E32.into());
        };
        let locator = {
            // The reference names the text under it, which is whole lines.
            let marked = address == "'<,'>" && (col || !text);
            self.vim.borrow().locator(col, range, marked)
        };
        let point = reovim_client_api::reference::format(
            &path,
            self.home_directory.borrow().as_deref(),
            locator,
        );
        let point = with_host(host, &point);
        if !text && !yank {
            return Ok(point);
        }
        let contents = if text {
            self.quoted_point(&path, &point, range)
        } else {
            Ok((point.clone(), point))
        };
        let (payload, row) = match contents {
            Ok(contents) => contents,
            Err(message) => {
                self.fails(message);
                return Ok(message.into());
            }
        };
        if !yank {
            self.says(&payload);
            return Ok(payload);
        }
        let kind = if text { Kind::Line } else { Kind::Char };
        let register = Register { text: payload, kind };
        self.did(ctx, |vim| vim.yank_point(register, address == "'<,'>"))?;
        self.says(&row);
        self.write_clipped(ctx)?;
        Ok(self.message())
    }

    /// The name to put in front of a reference, if asked for.
    fn host_in_front(&self, asked: bool) -> Option<String> {
        let host = self.host_name.borrow();
        host.clone().filter(|_| asked || self.sets("pointhost"))
    }

    fn sets(&self, option: &str) -> bool {
        self.vim.borrow().shown(option).as_deref() == Some("1\n")
    }

    /// The cursor's reference as it would be copied, after a change to how.
    pub(crate) fn point_sample(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Option<String>, Error> {
        if self.wherever(ctx, false)?.is_none() {
            return Ok(None);
        }
        let args = point::Args {
            address: String::new(),
            col: false,
            relative: false,
            yank: false,
            text: false,
            host: false,
        };
        self.point(ctx, crate::NONE, args).map(Some)
    }

    fn directory_point(
        &self,
        ctx: &dyn Calls,
        paths: String,
        yank: bool,
        visual: bool,
    ) -> Result<String, Error> {
        if !yank {
            return Ok(paths);
        }
        let row = alloc::format!("Copied {}", paths.replace('\n', ", "));
        let register = Register { text: paths, kind: Kind::Char };
        self.did(ctx, |v| v.yank_point(register, visual))?;
        self.says(&row);
        self.write_clipped(ctx)?;
        Ok(self.message())
    }

    fn quoted_point(
        &self,
        path: &str,
        point: &str,
        range: Option<(usize, usize)>,
    ) -> Result<(String, String), &'static str> {
        let (first, last) = range.ok_or("Select lines to copy")?;
        let language = reovim_client_api::filetypes::language(path);
        let payload = self.vim.borrow().fenced_point(
            point,
            (first, last),
            language.unwrap_or(""),
        )?;
        let n = last - first + 1;
        let unit = if n == 1 { "line" } else { "lines" };
        Ok((payload, alloc::format!("{point} ({n} {unit})")))
    }
}

impl Editor {
    /// `:goto LOCATOR`: the cursor where the locator names, or the
    /// locator said back when this view cannot read it. No range and
    /// no bang: a place is a place.
    fn goto_command(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: located::Args,
    ) -> Result<String, Error> {
        self.did(ctx, move |vim| vim.goto(&args.locator))
    }
}

impl Editor {
    /// `:search [--backward] [PATTERN]`: the `/` line by another
    /// door. The pattern is the rest of the line, verbatim, so
    /// `:search a b` looks for `a b`, and with none the prompt opens
    /// — `bind <C-s> search` makes `C-s` the `/` key and `bind <C-r>
    /// search --backward` the `?` key.
    fn search_command(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: sought::Args,
    ) -> Result<String, Error> {
        let sought::Args { backward, pattern } = args;
        self.did(ctx, move |vim| vim.searching(&pattern, backward))
    }
}

impl Editor {
    /// `:[range]s/PAT/REP/[flags]`, over the lines the address named,
    /// resolved once inside `did` so a failure's message
    /// stands through `ran`'s own clear. The spec is the rest of the
    /// line, spaces and all, so `:%s/^/> /` reaches Vim's own parser
    /// whole.
    fn subst(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: subst::Args,
    ) -> Result<String, Error> {
        let subst::Args { address, spec } = args;
        let sliced = self.slices.asked.take();
        let mut begun = false;
        let said = self.did(ctx, |vim| {
            vim.left_work();
            let spec = spec.strip_prefix('/').unwrap_or(&spec);
            let lines = vim.lines_of(&address);
            let refused =
                lines.and_then(|lines| vim.substitution(lines, spec)).err();
            begun = refused.is_none();
            refused.unwrap_or(Effect::Nothing)
        })?;
        if !begun || !self.work(ctx, sliced) {
            return Ok(said);
        }
        self.did(ctx, Vim::substituted)
    }
}

impl Editor {
    /// `:set OPTION...`, whose options are one argument and split
    /// themselves.
    fn option(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: &option::Args,
    ) -> Result<String, Error> {
        self.set_options(ctx, &args.options)
    }
}

fn with_host(host: Option<&str>, reference: &str) -> String {
    host.map_or_else(
        || reference.into(),
        |host| alloc::format!("{host}:{reference}"),
    )
}

/// `address`'s lines, `None` for an empty one — `:global`'s own
/// default, the whole buffer, and never the cursor line
/// [`Vim::lines_of`] would answer for it. `Err` is the message an
/// address that failed to resolve already said, returned directly so
/// [`Editor::did`] cannot lose it to `ran`'s own clear.
fn addressed(
    vim: &RefCell<Vim>,
    address: &str,
) -> Result<Option<(usize, usize)>, String> {
    if address.is_empty() {
        return Ok(None);
    }
    let mut vim = vim.borrow_mut();
    vim.lines_of(address)
        .map_or_else(|_| Err(vim.saying()), |range| Ok(Some(range)))
}

impl Editor {
    /// `:[range]d[elete] [register]`, the address resolved inside
    /// `did` so a failure's message stands through `ran`'s own
    /// clear.
    fn lines(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: lines::Args,
    ) -> Result<String, Error> {
        self.did(ctx, move |vim| {
            let lines = match vim.lines_of(&args.address) {
                Ok(lines) => lines,
                Err(effect) => return effect,
            };
            vim.delete(lines, &args.register)
        })
    }
}

pub fn arguments(name: &str) -> reovim_kernel_interface::Ty {
    use reovim_sdk::Typed;
    match name {
        "write" | "update" | "split" | "vsplit" | "new" | "vnew" | "tabnew" => {
            file::Args::ty()
        }
        "tabclose" | "tabonly" => tab_target::Args::ty(),
        "tabnext" | "tabprevious" | "tabmove" => tab_count::Args::ty(),
        "close" | "hide" | "only" => counted::Args::ty(),
        "edit" | "explore" | "wq" | "xit" | "exit" => opened::Args::ty(),
        "substitute" => subst::Args::ty(),
        "set" => option::Args::ty(),
        "colorscheme" => scheme::Args::ty(),
        "global" | "vglobal" => each::Args::ty(),
        "delete" => lines::Args::ty(),
        "buffer" | "bdelete" => numbered::Args::ty(),
        "bind" => bound::Args::ty(),
        "point" => point::Args::ty(),
        "goto" => located::Args::ty(),
        "search" => sought::Args::ty(),
        "pick" => picked::Args::ty(),
        "mount" => reovim_plugin_vim::bins::mounted::Args::ty(),
        "GitNextHunk" | "GitPreviousHunk" => {
            reovim_plugin_vim::bins::hunk_count::Args::ty()
        }
        "quit" | "cli" | "qall" | "wall" | "wqall" | "xall" => bang::Args::ty(),
        _ => plain::Args::ty(),
    }
}

impl Editor {
    fn colorscheme(
        &self,
        ctx: &dyn Calls,
        args: &scheme::Args,
    ) -> Result<String, Error> {
        if args.name.is_empty() {
            return Ok(crate::display_options::current_theme(ctx)?.name);
        }
        if args.name.chars().any(char::is_whitespace) {
            self.fails(&alloc::format!(
                "E185: Cannot find color scheme '{}'",
                args.name.escape_debug()
            ));
            return Ok(self.message());
        }
        self.set_options(ctx, &alloc::format!("colorscheme={}", args.name))
    }
}

impl Editor {
    pub(super) fn split_command(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: file::Args,
    ) -> Result<String, Error> {
        use reovim_plugin_vim::window_command::WindowCommand;
        let Some(size) = self.window_count(&args.address) else {
            return Ok(self.message());
        };
        let name = named(ctx, rd)?;
        let name = canonical(&name);
        let axis = if matches!(name, "vsplit" | "vnew") { 1 } else { 2 };
        let command =
            if args.path.is_empty() && matches!(name, "split" | "vsplit") {
                WindowCommand::Split { axis, size, before: true }
            } else {
                WindowCommand::Open { axis, size, path: args.path }
            };
        self.did(ctx, |_| Effect::Window(command))
    }

    pub(super) fn close_command(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: &counted::Args,
    ) -> Result<String, Error> {
        use reovim_plugin_vim::window_command::WindowCommand;
        let Some(index) = self.window_count(&args.address) else {
            return Ok(self.message());
        };
        let name = named(ctx, rd)?;
        let name = canonical(&name);
        if name == "close" && args.bang && self.discard_on_close(ctx, index)? {
            return Ok(self.message());
        }
        let command = if name == "only" {
            WindowCommand::Only(index)
        } else {
            WindowCommand::Close { index, quit: false }
        };
        self.did(ctx, |_| Effect::Window(command))
    }

    fn window_count(&self, address: &str) -> Option<usize> {
        if address.is_empty() {
            return Some(0);
        }
        if let Ok(count) = address.parse() {
            return Some(count);
        }
        self.fails("E16: Invalid range");
        None
    }
}

impl Editor {
    fn tab_new_command(
        &self,
        ctx: &dyn Calls,
        args: file::Args,
    ) -> Result<String, Error> {
        use reovim_plugin_vim::tab_command::TabCommand;
        self.did(ctx, |_| {
            Effect::Tab(TabCommand::New {
                address: args.address,
                path: args.path,
            })
        })
    }

    fn tab_target_command(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: tab_target::Args,
    ) -> Result<String, Error> {
        use reovim_plugin_vim::tab_command::TabCommand;
        let close = canonical(&named(ctx, rd)?) == "tabclose";
        let command = if close {
            TabCommand::Close { address: args.address, target: args.target }
        } else {
            TabCommand::Only { address: args.address, target: args.target }
        };
        let previous = self.discard_detached.replace(close && args.bang);
        let result = self.did(ctx, |_| Effect::Tab(command));
        self.discard_detached.set(previous);
        result
    }

    fn tab_count_command(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: tab_count::Args,
    ) -> Result<String, Error> {
        use reovim_plugin_vim::tab_command::TabCommand;
        let command = match canonical(&named(ctx, rd)?) {
            "tabnext" => {
                TabCommand::Next { address: args.address, count: args.count }
            }
            "tabprevious" => TabCommand::Previous {
                address: args.address,
                count: args.count,
            },
            _ => TabCommand::Move { address: args.address, target: args.count },
        };
        self.did(ctx, |_| Effect::Tab(command))
    }
}
