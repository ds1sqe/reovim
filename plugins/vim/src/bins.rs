//! Vim's canonical names and typed command declarations.
//!
//! Each name reports method 1, `value(Request { surface, args: Input })`.
//! The host reads range/bang from that surface's env and fills its private
//! effect arguments. No token-filling parser or method-0 entry point runs.
//! Results preserve Vim messages as `Ok` or `Err` values.

use alloc::vec::Vec;

use reovim_kernel_interface::Decl;

reovim_sdk::declare! {
    /// A name that reads nothing after it: `cquit`,
    /// `nohlsearch`.
    api plain ver 1 {
    }
    record Args {}
}

reovim_sdk::declare! {
    /// A name that reads a bang and nothing else: `quit`, `cli`.
    api bang ver 1 {
    }
    record Args { bang: bool }
}

reovim_sdk::declare! {
    /// `write`: a bang, a range and a path. `address` is the range's
    /// own text — `:{range}w PATH` writes the lines it names apart.
    /// The path is the rest of the line, as nvim's is: `:w my file`
    /// names one file. Split/new commands reuse this shape with `address`
    /// naming their new extent in cells.
    api file ver 1 {
    }
    record Args { bang: bool, address: utf8(256), path: rest(512) }
}

reovim_sdk::declare! {
    /// `edit` and `explore`: a bang and a path, the rest of the line
    /// as nvim reads it (`:e my file` opens one file). No `address`:
    /// nvim answers E481 for a range on either, and a record that
    /// declares no field for the `--address` the engine's `ex` puts
    /// on the line is what the host words that way.
    api opened ver 1 {
    }
    record Args { bang: bool, path: rest(512) }
}

reovim_sdk::declare! {
    /// A window index and optional force: `close` and `only`.
    api counted ver 1 {}
    record Args { bang: bool, address: utf8(256) }
}

reovim_sdk::declare! {
    /// A tab selection with optional force: `tabclose` and `tabonly`.
    api tab_target ver 1 {}
    record Args { bang: bool, address: utf8(256), target: rest(64) }
}

reovim_sdk::declare! {
    /// A tab count or move destination, resolved against Client tabs.
    api tab_count ver 1 {}
    record Args { address: utf8(256), count: rest(64) }
}

reovim_sdk::declare! {
    /// `substitute`, its pattern and replacement over a range: the
    /// address as text, resolved once through [`Vim::lines_of`]
    /// (`reovim_plugin_vim::Vim`) at the run.
    api subst ver 1 {
    }
    record Args { address: utf8(256), spec: rest(256) }
}

reovim_sdk::declare! {
    /// `set`, whose options are the rest of the line. No `address`:
    /// `:'<,'>set ic` is E481 in nvim.
    api option ver 1 {
    }
    record Args { options: rest(128) }
}

reovim_sdk::declare! {
    /// Select a named Client theme, or report the current name.
    api scheme ver 1 {}
    record Args { name: utf8(64) }
}

reovim_sdk::declare! {
    /// A global selection and the command to run on every marked line.
    api each ver 1 {
    }
    record Args { bang: bool, address: utf8(256), spec: rest(512) }
}

reovim_sdk::declare! {
    /// Whole lines deleted into an optional register, as many as an
    /// optional count after it says.
    api lines ver 1 {
    }
    record Args { address: utf8(256), register: utf8(256) }
}

reovim_sdk::declare! {
    /// Select or close a draft by its name under the Client's
    /// buffers. The name is the rest of the line: nvim's `:b my file`
    /// names the draft over `my file`.
    api numbered ver 1 {
    }
    record Args { bang: bool, name: rest(64) }
}

reovim_sdk::declare! {
    /// A source view provider selected by its Module name.
    api mounted ver 1 {}
    record Args { name: utf8(64) }
}

/// First word of a group declaration in a binding script.
///
/// ```
/// use reovim_plugin_vim::bins::GROUP;
/// let mut vim = reovim_plugin_vim::Vim::default();
/// vim.name_group("x", "extra");
/// assert!(vim.bindings().contains(&format!("bind {GROUP} x \"extra\"")));
/// ```
pub const GROUP: &str = "-group";

reovim_sdk::declare! {
    /// `bind`: the keys and the `:` line they run. The line is the
    /// rest of this one, so a bound line may hold a flag of its own
    /// (`bind <C-r> search --backward`) and a `>` of its own
    /// (`bind <Leader>y point | put /self/dev/clipboard`); it is as long
    /// as a `:` line, which the resolver's `Command` bounds at 4096.
    /// A quoted LINE opts into a third optional presentation doc; legacy
    /// unquoted lines retain their entire rest, including pipes/spaces.
    /// `bind -group <Leader>n "notes"` names a group. In this form keys
    /// is GROUP, line is the prefix, doc the name and conditions empty.
    api bound ver 3 {
    }
    record Args {
        keys: utf8(64),
        line: rest(4096),
        doc: utf8(256),
        conditions: utf8(4096)
    }
}

reovim_sdk::declare! {
    /// `point`: where the cursor or the selection is, and how to
    /// spell it. The address, empty for none, is the host's to
    /// resolve through [`crate::Vim::lines_of`] — a selection's is
    /// put on the line as `'<,'>` text, as `binding` and the `:`
    /// prompt both do, not read here at all.
    /// `host`, `relative` and `text` add to what the options of the
    /// same names have set.
    api point ver 2 {
    }
    record Args {
        address: utf8(256), col: bool, relative: bool, yank: bool, text: bool,
        host: bool
    }
}

reovim_sdk::declare! {
    /// `goto`: where in the text to land, in the grammar `point`
    /// writes it. One argument and nothing else; another domain's
    /// locator is said back, never read.
    api located ver 1 {
    }
    record Args { locator: utf8(64) }
}

reovim_sdk::declare! {
    /// `search`: a pattern to look for and the way to go. The pattern
    /// is the rest of the line, verbatim, so `:search a b` looks for
    /// `a b`; none at all opens the prompt, which is what makes a key
    /// bound to this name the `/` key.
    api sought ver 1 {
    }
    record Args { backward: bool, pattern: rest(1024) }
}

reovim_sdk::declare! {
    /// Open one of Vim's declared picker sources.
    api picked ver 1 {}
    record Args { source: utf8(16) }
}

reovim_sdk::declare! {
    use reovim_client_api::chrome::picker::Item;
    /// One normalized page from the filesystem's declared path scan.
    /// `from` is opaque; `first` assigns stable opaque ids across pages.
    /// Overflow refuses NoSpace, with no silent trimming or ignore rules.
    api pick_source ver 1 {
        0 files(args: Files) -> Page: READ;
    }
    record Files { root: Rd, from: utf8(4096), first: u64 }
    record Page { items: [Item; 2048], next: utf8(4096) }
}

reovim_sdk::declare! {
    /// Counted Git hunk navigation through the Client presentation owner.
    api hunk_count ver 1 {}
    record Args { count: u64 }
}

/// The full names, each with the declaration of the shape it takes.
///
/// [`abbreviated`] is every shorter name nvim also takes for one of
/// them, the same shape. Registered under `/self/vim/bin` as data at
/// `start`, both tables: the shell's PATH lookup is by exact name, so
/// no order here resolves a prefix the way it once did.
#[must_use]
pub fn declared() -> [(&'static str, Decl); 69] {
    let (plain, bang, opened) = (plain::decl(), bang::decl(), opened::decl());
    [
        ("write", file::decl()),
        ("update", file::decl()),
        ("wq", opened.clone()),
        ("quit", bang.clone()),
        ("xit", opened.clone()),
        ("exit", opened.clone()),
        ("cquit", plain.clone()),
        ("substitute", subst::decl()),
        ("set", option::decl()),
        ("options", plain.clone()),
        ("colorscheme", scheme::decl()),
        ("nohlsearch", plain.clone()),
        ("split", file::decl()),
        ("vsplit", file::decl()),
        ("new", file::decl()),
        ("vnew", file::decl()),
        ("close", counted::decl()),
        ("hide", counted::decl()),
        ("only", counted::decl()),
        ("tabnew", file::decl()),
        ("tabclose", tab_target::decl()),
        ("tabonly", tab_target::decl()),
        ("tabnext", tab_count::decl()),
        ("tabprevious", tab_count::decl()),
        ("tabmove", tab_count::decl()),
        ("checktime", plain.clone()),
        ("edit", opened.clone()),
        ("explore", opened),
        ("cli", bang.clone()),
        ("global", each::decl()),
        ("vglobal", each::decl()),
        ("delete", lines::decl()),
        ("buffer", numbered::decl()),
        ("buffers", plain.clone()),
        ("messages", plain.clone()),
        ("jumps", plain.clone()),
        ("bnext", plain.clone()),
        ("bprevious", plain.clone()),
        ("bdelete", numbered::decl()),
        ("qall", bang.clone()),
        ("wall", bang.clone()),
        ("wqall", bang.clone()),
        ("xall", bang),
        ("FipeRun", plain.clone()),
        ("FipeRunNext", plain.clone()),
        ("FipeRunAll", plain.clone()),
        ("FipeRestart", plain.clone()),
        ("FipeRepl", plain.clone()),
        ("DiagnosticNext", plain.clone()),
        ("DiagnosticPrevious", plain.clone()),
        ("GitNextHunk", hunk_count::decl()),
        ("GitPreviousHunk", hunk_count::decl()),
        ("GitStageHunk", plain.clone()),
        ("GitResetHunk", plain.clone()),
        ("GitPreviewHunk", plain.clone()),
        ("GitBlameLine", plain.clone()),
        ("GitBranches", plain.clone()),
        ("GitLog", plain),
        // Reovim's own, none of nvim's: no abbreviation of any.
        ("ExplorerToggle", plain::decl()),
        ("WindowMode", plain::decl()),
        ("cancel", plain::decl()),
        ("bind", bound::decl()),
        ("point", point::decl()),
        ("goto", located::decl()),
        ("search", sought::decl()),
        ("pick", picked::decl()),
        ("sg", plain::decl()),
        ("mount", mounted::decl()),
        ("umount", plain::decl()),
    ]
    .map(|(name, decl)| (name, command_decl(name, decl)))
}

/// `decl` with the method of the command `name`. Commands of one shape
/// may differ in what they answer: one that answers text is an api of
/// another name, `file_text` beside `file`.
fn command_decl(name: &str, mut decl: Decl) -> Decl {
    use reovim_kernel_interface::{Field, Method, Rights, Ty};
    let input = match name {
        "write" | "update" | "split" | "vsplit" | "new" | "vnew" | "tabnew" => {
            <file::Args as reovim_sdk::Typed>::ty()
        }
        "close" | "hide" | "only" => <counted::Args as reovim_sdk::Typed>::ty(),
        "tabclose" | "tabonly" => <tab_target::Args as reovim_sdk::Typed>::ty(),
        "tabnext" | "tabprevious" | "tabmove" => {
            <tab_count::Args as reovim_sdk::Typed>::ty()
        }
        "edit" | "explore" | "wq" | "xit" | "exit" => {
            <opened::Args as reovim_sdk::Typed>::ty()
        }
        "substitute" => <subst::Args as reovim_sdk::Typed>::ty(),
        "set" => <option::Args as reovim_sdk::Typed>::ty(),
        "colorscheme" => <scheme::Args as reovim_sdk::Typed>::ty(),
        "global" | "vglobal" => <each::Args as reovim_sdk::Typed>::ty(),
        "delete" => <lines::Args as reovim_sdk::Typed>::ty(),
        "buffer" | "bdelete" => <numbered::Args as reovim_sdk::Typed>::ty(),
        "bind" => <bound::Args as reovim_sdk::Typed>::ty(),
        "point" => <point::Args as reovim_sdk::Typed>::ty(),
        "goto" => <located::Args as reovim_sdk::Typed>::ty(),
        "search" => <sought::Args as reovim_sdk::Typed>::ty(),
        "pick" => <picked::Args as reovim_sdk::Typed>::ty(),
        "mount" => <mounted::Args as reovim_sdk::Typed>::ty(),
        "GitNextHunk" | "GitPreviousHunk" => {
            <hunk_count::Args as reovim_sdk::Typed>::ty()
        }
        "quit" | "cli" | "qall" | "wall" | "wqall" | "xall" => {
            <bang::Args as reovim_sdk::Typed>::ty()
        }
        _ => <plain::Args as reovim_sdk::Typed>::ty(),
    };
    let Ty::Record(_, fields) = &input else {
        unreachable!("a Vim bin takes an Args record")
    };
    let args = fields
        .iter()
        .filter(|field| !matches!(field.name.as_str(), "address" | "bang"))
        .cloned()
        .map(|mut field| {
            if let Ty::Rest(max) = field.ty {
                field.ty = Ty::Utf8(max);
            }
            field
        })
        .collect();
    let field = |name: &str, ty| Field { name: name.into(), ty };
    let output = if matches!(
        name,
        "global"
            | "vglobal"
            | "write"
            | "update"
            | "substitute"
            | "set"
            | "colorscheme"
            | "edit"
            | "checktime"
            | "explore"
            | "buffer"
            | "buffers"
            | "messages"
            | "jumps"
            | "bnext"
            | "bprevious"
            | "point"
            | "cancel"
    ) {
        decl.api.push_str("_text");
        Ty::Utf8(65536)
    } else {
        Ty::Unit
    };
    decl.methods.push(Method {
        number: 1,
        name: "value".into(),
        input_name: Some("request".into()),
        input: Ty::Record(
            "Request".into(),
            alloc::vec![
                field("surface", Ty::Utf8(256)),
                field("args", Ty::Record("Input".into(), args)),
            ],
        ),
        output: Ty::Choice(
            "Result".into(),
            alloc::vec![field("Ok", output), field("Err", Ty::Utf8(65536)),],
        ),
        right: Rights::READ,
    });
    decl
}

/// The shortest legal abbreviation of a name, and the name itself:
/// `:help`'s own `w[rite]` read as the pair `(1, "write")`, nvim's
/// own minimum for every name it has, `cq[uit]` included — `c` is
/// nvim's `:change`, which reovim has not, and a name nvim never
/// spells this way is better E492 than something else. `explore` and
/// `cli` are reovim's own. `edit` takes `e`/`ed`/`edi`, so `explore`
/// starts at `ex`. `cli` has no abbreviation: `cl` belongs to nvim's
/// quickfix list, and `clo` starts `close`. `wq`, `buffers`, `bind`,
/// `point`, `goto` and `search` take no shorter form either.
static ABBREVIATED: &[(&str, usize)] = &[
    ("write", 1),
    ("update", 2),
    ("quit", 1),
    ("xit", 1),
    ("exit", 3),
    ("cquit", 2),
    ("substitute", 1),
    ("set", 2),
    ("colorscheme", 4),
    ("nohlsearch", 3),
    ("messages", 3),
    ("edit", 1),
    ("explore", 2),
    ("cli", 3),
    ("split", 2),
    ("vsplit", 2),
    ("close", 3),
    ("hide", 3),
    ("only", 2),
    ("tabclose", 4),
    ("tabonly", 4),
    ("tabnext", 4),
    ("tabprevious", 4),
    ("tabmove", 4),
    ("vnew", 3),
    ("global", 1),
    ("vglobal", 1),
    ("delete", 1),
    ("buffer", 1),
    ("bnext", 2),
    ("bprevious", 2),
    ("bdelete", 2),
    ("qall", 2),
    ("wall", 2),
    ("wqall", 3),
    ("xall", 2),
];

/// Every abbreviation nvim takes for a name it has, next to the full
/// name it stands for.
///
/// `w[rite]`'s brackets read out whole, `w`,
/// `wr`, `wri`, `writ` for `write`, the full spelling itself being
/// [`declared`]'s own and not repeated here. Registered under
/// `/self/vim/bin` the same as a full name, the exact same
/// declaration, so the shell's exact-name lookup finds either.
#[must_use]
pub fn abbreviated() -> Vec<(&'static str, &'static str)> {
    ABBREVIATED
        .iter()
        .flat_map(|(name, min)| {
            (*min..name.len()).map(move |n| (&name[..n], *name))
        })
        .collect()
}

/// The full name `name` stands for.
///
/// Itself where it already is one, else the one [`abbreviated`]
/// answers for it, else `name` back unchanged — every name a `:`
/// line's dispatch is ever handed is one `/self/vim/bin` registered,
/// so that last case names nothing real.
///
/// Read straight off the table [`abbreviated`] expands, as the tree
/// holds it: `name` stands for `full` exactly where it is a prefix of
/// it no shorter than that name's minimum and shorter than the whole
/// spelling, so the expanded abbreviation table is never built here.
#[must_use]
pub fn canonical(name: &str) -> &str {
    let stands_for = |(full, min): &&(&'static str, usize)| {
        (*min..full.len()).contains(&name.len()) && full.starts_with(name)
    };
    ABBREVIATED.iter().find(stands_for).map_or(name, |(full, _)| *full)
}

impl crate::Quit {
    /// The quit requested by a canonical command with no arguments.
    ///
    /// ```
    /// use reovim_plugin_vim::{Quit, bins::canonical};
    /// assert_eq!(Quit::command(canonical("qa"), true), Some(Quit::All(true)));
    /// assert_eq!(Quit::command("cquit", true), None);
    /// ```
    #[must_use]
    pub fn command(name: &str, bang: bool) -> Option<Self> {
        match name {
            "cquit" if !bang => Some(Self::Abort),
            "quit" if bang => Some(Self::Force),
            "quit" => Some(Self::Ask),
            "qall" => Some(Self::All(bang)),
            "wqall" | "xall" => Some(Self::WriteAll(bang)),
            _ => None,
        }
    }

    /// Whether this quit leaves changes that nobody asked to save.
    ///
    /// ```
    /// use reovim_plugin_vim::Quit;
    /// assert!(Quit::Force.forced());
    /// assert!(!Quit::WriteAll(true).forced());
    /// ```
    #[must_use]
    pub const fn forced(self) -> bool {
        matches!(self, Self::Force | Self::All(true) | Self::Abort)
    }
}

#[cfg(test)]
mod tests {
    use super::{abbreviated, canonical, declared};

    #[test]
    fn an_abbreviation_is_a_name_nvim_takes_and_none_others() {
        let short = abbreviated();
        assert!(short.contains(&("s", "substitute")));
        assert!(short.contains(&("su", "substitute")));
        assert!(short.contains(&("se", "set")));
        assert!(short.contains(&("w", "write")));
        assert!(short.contains(&("noh", "nohlsearch")));
        assert!(short.contains(&("bd", "bdelete")));
        assert!(short.contains(&("ex", "explore")), "e/ed/edi are edit's");
        assert!(short.contains(&("cq", "cquit")), "c is nvim's :change");
        assert!(!short.iter().any(|(s, _)| *s == "c"), "c names nothing");
        assert!(!short.iter().any(|(short, _)| *short == "cl"));
        assert!(short.contains(&("clo", "close")));
        // The rest of reovim's own take no shorter form at all.
        for name in ["wq", "buffers", "bind", "point", "goto", "search"] {
            assert!(
                !short.iter().any(|(_, full)| *full == name),
                "{name} has no abbreviation"
            );
        }
        // Every abbreviation is shorter than the name it stands for,
        // and stands for one `declared` actually has.
        let full: alloc::vec::Vec<&str> =
            declared().iter().map(|(name, _)| *name).collect();
        for (short, name) in short {
            assert!(short.len() < name.len(), "{short} {name}");
            assert!(full.contains(&name), "{name} is not a declared name");
        }
    }

    #[test]
    fn canonical_reads_a_short_name_back_to_its_own() {
        assert_eq!(canonical("s"), "substitute");
        assert_eq!(canonical("se"), "set");
        assert_eq!(canonical("write"), "write", "already full");
        assert_eq!(canonical("wq"), "wq", "none of nvim's, none shorter");
        assert_eq!(canonical("cq"), "cquit");
        assert_eq!(canonical("c"), "c", "nvim's :change, which is not here");
    }
}
