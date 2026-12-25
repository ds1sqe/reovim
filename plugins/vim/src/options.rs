//! Vim's option vocabulary and the words accepted by `:set`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::Values;
use reovim_client_api::windows::{
    AUTORESIZE, AUTOZOOM, FOCUSCOLUMNS, UPSTREAM,
};

use crate::{Effect, Vim, search::Options};

#[derive(Clone, Copy)]
enum Kind {
    Boolean,
    Value,
    Presets(&'static str),
}

struct View {
    read: fn(&Values) -> String,
    write: fn(&mut Vim, &str) -> bool,
    inherit: fn(&Values, &mut Values),
    same: fn(&Values, &Values) -> bool,
}

impl View {
    fn apply(&self, vim: &mut Vim, value: &str, reset: bool) -> bool {
        if !(self.write)(vim, value) {
            return false;
        }
        if reset {
            // Hidden listchars retain glyph and style beyond their encoding.
            (self.inherit)(&Values::default(), &mut vim.window.view_options);
        }
        (self.inherit)(&vim.window.view_options, &mut vim.view_defaults);
        vim.reflowed();
        true
    }
}

enum Owner {
    Search(fn(&mut Options) -> &mut bool),
    View(View),
    Leader,
    Timeout,
    Output,
    Explorer,
    Client(&'static str),
}

/// One option's long name, accepted alias and storage.
///
/// ```
/// use reovim_plugin_vim::options::parse;
/// assert_eq!(parse("nonu").unwrap().unwrap().spec.name, "number");
/// ```
pub struct OptionSpec {
    /// Canonical name used for cells and feedback.
    pub name: &'static str,
    short: &'static str,
    kind: Kind,
    owner: Owner,
}

macro_rules! search {
    ($field:ident, $short:literal) => {
        OptionSpec {
            name: stringify!($field),
            short: $short,
            kind: Kind::Boolean,
            owner: Owner::Search(|s| &mut s.$field),
        }
    };
}

macro_rules! view {
    ($name:literal, $short:literal, $field:ident, $kind:expr,
     $read:expr, $write:expr) => {
        OptionSpec {
            name: $name,
            short: $short,
            kind: $kind,
            owner: Owner::View(View {
                read: $read,
                write: $write,
                inherit: |v, d| d.$field.clone_from(&v.$field),
                same: |left, right| left.$field == right.$field,
            }),
        }
    };
}

macro_rules! flag {
    ($name:literal, $short:literal, $field:ident) => {
        view!(
            $name,
            $short,
            $field,
            Kind::Boolean,
            |v| bit(v.$field).into(),
            |vim, value| {
                vim.window.view_options.$field = value == "1";
                true
            }
        )
    };
}

macro_rules! value {
    ($name:literal, $short:literal, $field:ident, $setter:ident) => {
        view!(
            $name,
            $short,
            $field,
            Kind::Value,
            |v| v.$field.to_string(),
            Vim::$setter
        )
    };
}

const fn client(
    name: &'static str,
    short: &'static str,
    kind: Kind,
    default: &'static str,
) -> OptionSpec {
    OptionSpec { name, short, kind, owner: Owner::Client(default) }
}

/// Options in cell registration order. Compatibility no-ops have no cell.
///
/// ```
/// use reovim_plugin_vim::options::OPTIONS;
/// assert!(OPTIONS.iter().any(|s| s.name == "scrolloff"));
/// ```
pub static OPTIONS: &[OptionSpec] = &[
    search!(ignorecase, "ic"),
    search!(smartcase, "scs"),
    search!(hlsearch, "hls"),
    search!(vi, ""),
    search!(pointhost, ""),
    search!(pointrelative, ""),
    search!(pointtext, ""),
    OptionSpec {
        name: "leader",
        short: "",
        kind: Kind::Value,
        owner: Owner::Leader,
    },
    OptionSpec {
        name: "timeoutlen",
        short: "tm",
        kind: Kind::Value,
        owner: Owner::Timeout,
    },
    flag!("number", "nu", number),
    flag!("relativenumber", "rnu", relativenumber),
    flag!("wrap", "", wrap),
    flag!("linebreak", "lbr", break_words),
    flag!("breakindent", "bri", align_continuations),
    value!("showbreak", "sbr", continuation_mark, set_showbreak),
    flag!("cursorline", "cul", cursorline),
    flag!("indentguides", "", indentguides),
    flag!("rainbowbrackets", "", paint_brackets),
    flag!("conceal", "", hide_markers),
    flag!("syntax", "", syntax),
    view!(
        "colorcolumn",
        "cc",
        colorcolumn,
        Kind::Value,
        |v| v
            .colorcolumn
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(","),
        Vim::set_columns
    ),
    value!("scrolloff", "so", scrolloff, set_scrolloff),
    value!("sidescrolloff", "siso", side_margin, set_side_margin),
    flag!("list", "", list),
    view!(
        "listchars",
        "lcs",
        listchars,
        Kind::Value,
        |v| crate::view_options::blanks_text(&v.listchars),
        Vim::set_blanks
    ),
    value!("signcolumn", "scl", signcolumn, set_signcolumn),
    value!("foldlevel", "fdl", foldlevel, set_foldlevel),
    value!("foldcolumn", "fdc", foldcolumn, set_foldcolumn),
    value!("tabstop", "ts", tabstop, set_tabstop),
    value!("shiftwidth", "sw", shiftwidth, set_shiftwidth),
    value!("foldmethod", "fdm", foldmethod, set_foldmethod),
    value!("foldignore", "fdi", foldignore, set_foldignore),
    client("scrollbar", "", Kind::Boolean, "1"),
    client("kinetic", "", Kind::Boolean, "0"),
    client(AUTORESIZE, "", Kind::Boolean, "1"),
    client(AUTOZOOM, "", Kind::Boolean, "1"),
    client(FOCUSCOLUMNS, "", Kind::Boolean, "1"),
    client(UPSTREAM, "", Kind::Value, "ask"),
    client("showtabline", "stal", Kind::Value, "1"),
    client("colorscheme", "", Kind::Presets("/self/dev/theme"), "default"),
    OptionSpec {
        name: "output",
        short: "",
        kind: Kind::Value,
        owner: Owner::Output,
    },
    OptionSpec {
        name: "explorer",
        short: "",
        kind: Kind::Value,
        owner: Owner::Explorer,
    },
];

const fn bit(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

impl OptionSpec {
    /// Whether the option accepts on, off and toggle.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// assert!(parse("nu").unwrap().unwrap().spec.boolean());
    /// ```
    #[must_use]
    pub const fn boolean(&self) -> bool {
        matches!(self.kind, Kind::Boolean)
    }

    /// Whether `NAME!` has a declared successor.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// assert!(parse("colorscheme?").unwrap().unwrap().spec.can_toggle());
    /// ```
    #[must_use]
    pub const fn can_toggle(&self) -> bool {
        !matches!(self.kind, Kind::Value)
    }

    /// Whether the Client owns the live setting.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// assert!(parse("kinetic").unwrap().unwrap().spec.client_owned());
    /// ```
    #[must_use]
    pub const fn client_owned(&self) -> bool {
        matches!(self.owner, Owner::Client(_))
    }

    /// Render the canonical name and the resulting value on the message row.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// let word = parse("wrap!").unwrap().unwrap();
    /// assert_eq!(word.spec.feedback("1", true), "wrap: already on");
    /// ```
    #[must_use]
    pub fn feedback(&self, raw: &str, already: bool) -> String {
        let value = self.display(raw);
        let prefix = if already { "already " } else { "" };
        format!("{}: {prefix}{value}", self.name)
    }

    /// Human-readable option value for the row, list or hint.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// let word = parse("wrap!").unwrap().unwrap();
    /// assert_eq!(word.spec.display("0"), "off");
    /// ```
    #[must_use]
    pub fn display<'a>(&self, raw: &'a str) -> &'a str {
        if !self.boolean() {
            return raw;
        }
        if raw == "1" { "on" } else { "off" }
    }

    /// The option as stored in the specified window, or None for a Client
    /// setting. The binary listchars cell has its own typed encoding.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// let word = parse("wrap!").unwrap().unwrap();
    /// assert_eq!(word.spec.read_at(&vim, Rd(1)).unwrap().as_deref(),
    ///            Some("0"));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn read_at(
        &self,
        vim: &Vim,
        window: crate::Rd,
    ) -> Result<Option<String>, crate::Error> {
        Ok(match &self.owner {
            Owner::View(view) => Some((view.read)(vim.window_options(window)?)),
            _ => self.read(vim),
        })
    }

    fn read(&self, vim: &Vim) -> Option<String> {
        match &self.owner {
            Owner::View(view) => Some((view.read)(vim.view_options())),
            Owner::Search(field) => {
                let mut options = vim.search.options;
                Some(bit(*field(&mut options)).into())
            }
            Owner::Explorer => Some(vim.explorer_place().into()),
            Owner::Output => Some(vim.output_place().into()),
            Owner::Timeout => Some(vim.keymap.timeout_ms.to_string()),
            Owner::Leader => Some(vim.keymap.leader.clone()),
            Owner::Client(_) => None,
        }
    }

    fn default_value(&self) -> String {
        match &self.owner {
            Owner::View(view) => (view.read)(&Values::default()),
            Owner::Search(field) => bit(*field(&mut Options::default())).into(),
            Owner::Explorer => "side".into(),
            Owner::Output => "bottom".into(),
            Owner::Timeout => crate::keymap::DEFAULT_TIMEOUT_MS.to_string(),
            Owner::Leader => crate::keymap::DEFAULT_LEADER.into(),
            Owner::Client(value) => (*value).into(),
        }
    }

    fn write(&self, vim: &mut Vim, value: &str, reset: bool) -> bool {
        match &self.owner {
            Owner::View(view) => return view.apply(vim, value, reset),
            Owner::Search(field) => {
                *field(&mut vim.search.options) = value == "1";
            }
            Owner::Explorer => {
                vim.explorer_place = match value {
                    "side" => None,
                    "float" => Some("float"),
                    "window" => Some("window"),
                    _ => return false,
                };
            }
            Owner::Output if matches!(value, "bottom" | "float") => {
                vim.float_output = value == "float";
            }
            Owner::Timeout if let Ok(ms) = value.parse() => {
                vim.keymap.timeout_ms = ms;
            }
            Owner::Leader if vim.keymap.read(value).is_some() => {
                vim.keymap.leader = value.into();
                vim.keymap.changed();
                vim.refresh_held_binding();
            }
            _ => return false,
        }
        true
    }
}

/// Lookup by canonical name or Vim alias.
fn named(name: &str) -> Option<&'static OptionSpec> {
    OPTIONS
        .iter()
        .find(|o| name == o.name || (!name.is_empty() && name == o.short))
}

/// A parsed operation on one known option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change<'a> {
    /// Report the current value.
    Query,
    /// Replace with the supplied value.
    Set(&'a str),
    /// Invert a boolean or advance to the next preset.
    Toggle,
    /// Restore the declared default.
    Reset,
}

/// One validated set word with its option and operation.
///
/// ```
/// use reovim_plugin_vim::options::parse;
/// assert_eq!(parse("so=3").unwrap().unwrap().spec.name, "scrolloff");
/// ```
#[derive(Clone, Copy)]
pub struct Word<'a> {
    /// The entry shared by completion, cells, the list and hints.
    pub spec: &'static OptionSpec,
    spelling: &'a str,
    change: Change<'a>,
}

impl Word<'_> {
    /// Whether the word writes a value.
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// assert!(!parse("wrap?").unwrap().unwrap().writes());
    /// ```
    #[must_use]
    pub const fn writes(self) -> bool {
        !matches!(self.change, Change::Query)
    }

    /// Whether the word selects the next state.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// assert!(parse("invnu").unwrap().unwrap().toggles());
    /// ```
    #[must_use]
    pub fn toggles(self) -> bool {
        self.change == Change::Toggle
    }

    /// The requested value in cell notation, or None for a query.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// let word = parse("wrap!").unwrap().unwrap();
    /// let next = word.value("1", |_, _| unreachable!()).unwrap();
    /// assert_eq!(next.as_deref(), Some("0"));
    /// ```
    ///
    /// # Errors
    /// Propagates the preset lookup error for a cycling value option.
    pub fn value(
        self,
        current: &str,
        next_preset: impl FnOnce(&str, &str) -> Result<String, crate::Error>,
    ) -> Result<Option<String>, crate::Error> {
        Ok(match self.change {
            Change::Query => None,
            Change::Set(value) => Some(value.into()),
            Change::Toggle => match self.spec.kind {
                Kind::Boolean => Some(bit(current != "1").into()),
                Kind::Presets(path) => Some(next_preset(path, current)?),
                Kind::Value => return Err(crate::Error::Invalid),
            },
            Change::Reset => Some(self.spec.default_value()),
        })
    }
}

/// Parse one set word. `incsearch` is accepted for init compatibility.
///
/// ```
/// use reovim_plugin_vim::options::parse;
/// assert!(parse("nofoldmethod").is_err());
/// assert!(parse("incsearch").unwrap().is_none());
/// ```
///
/// # Errors
/// E518 for an unknown option, E474 for a form its kind cannot take.
pub fn parse(word: &str) -> Result<Option<Word<'_>>, String> {
    let (base, value) =
        word.split_once('=').map_or((word, None), |(n, v)| (n, Some(v)));
    let (base, suffix) = base
        .strip_suffix(['!', '?', '&'])
        .map_or((base, ""), |n| (n, &base[n.len()..]));
    let (name, prefix) = base.strip_prefix("no").map_or_else(
        || base.strip_prefix("inv").map_or((base, ""), |n| (n, "inv")),
        |n| (n, "no"),
    );
    if matches!(name, "incsearch" | "is") {
        return if value.is_none() && suffix.is_empty() && prefix != "inv" {
            Ok(None)
        } else {
            Err(invalid(word))
        };
    }
    let spec =
        named(name).ok_or_else(|| format!("E518: Unknown option: {word}"))?;
    let change = match (prefix, suffix, value) {
        ("", "", Some(value)) if !spec.boolean() => Change::Set(value),
        ("", "?", None) => Change::Query,
        ("", "&", None) => Change::Reset,
        ("", "", None) if !spec.boolean() => Change::Query,
        ("", "", None) => Change::Set("1"),
        ("no", "", None) if spec.boolean() => Change::Set("0"),
        ("inv", "", None) if spec.boolean() => Change::Toggle,
        ("", "!", None) if spec.can_toggle() => Change::Toggle,
        _ => return Err(invalid(word)),
    };
    Ok(Some(Word { spec, change, spelling: word }))
}

fn invalid(word: &str) -> String {
    format!("E474: Invalid argument: {word}")
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Wrapping {
    prose: bool,
    wrap: Option<bool>,
    words: Option<bool>,
}

impl Wrapping {
    fn changed(&mut self, name: &str, view: &mut Values, init: bool) {
        let (choice, value) = match name {
            "wrap" => (&mut self.wrap, &mut view.wrap),
            "linebreak" => (&mut self.words, &mut view.break_words),
            _ => return,
        };
        if init {
            *value = choice.unwrap_or(self.prose || *value);
        } else {
            *choice = Some(*value);
        }
    }

    fn resolve(self, view: &mut Values, defaults: &Values) {
        view.wrap = self.wrap.unwrap_or(self.prose || defaults.wrap);
        view.break_words =
            self.words.unwrap_or(self.prose || defaults.break_words);
    }
}

impl Vim {
    /// Where a directory opens in this session.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.explorer_place(), "side");
    /// vim.set("explorer=window");
    /// assert_eq!(vim.explorer_place(), "window");
    /// ```
    #[must_use]
    pub fn explorer_place(&self) -> &'static str {
        self.explorer_place.unwrap_or("side")
    }

    /// The requested place for the next command listing.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.set("output=float");
    /// assert_eq!(vim.output_place(), "float");
    /// ```
    #[must_use]
    pub const fn output_place(&self) -> &'static str {
        if self.float_output { "float" } else { "bottom" }
    }

    /// Apply filename defaults after installing a window's Buffer.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.window_prose(Rd(1), true).unwrap();
    /// assert!(vim.view_options().wrap);
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn window_prose(
        &mut self,
        window: crate::Rd,
        prose: bool,
    ) -> Result<(), crate::Error> {
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(crate::Error::Gone)?
        };
        state.wrapping.prose = prose;
        state.wrapping.resolve(&mut state.view_options, &self.view_defaults);
        Ok(())
    }

    /// Why `value` was not taken: a right level needs folds to act on.
    fn untaken(&self, word: &Word<'_>, value: &str) -> String {
        let level = word.spec.name == "foldlevel";
        if level && value.parse::<u32>().is_ok() && self.window.folds.left_out()
        {
            return crate::folds::LEFT_OUT.into();
        }
        invalid(word.spelling)
    }

    /// Apply one parsed Vim-owned option using its owner's validation.
    ///
    /// # Errors
    /// The Vim diagnostic when the operation or value is refused.
    fn apply_option(
        &mut self,
        word: Word<'_>,
        init: bool,
    ) -> Result<String, String> {
        let spec = word.spec;
        if self.is_paged() && spec.name.starts_with("fold") {
            self.held.lacking = true;
            return Err("Unsupported folds in a paged view".into());
        }
        let before = match (&spec.owner, spec.name, init) {
            (Owner::View(view), "wrap" | "linebreak", true) => {
                (view.read)(&self.view_defaults)
            }
            _ => spec.read(self).ok_or_else(|| invalid(word.spelling))?,
        };
        let next = word
            .value(&before, |_, _| Err(crate::Error::Unsupported))
            .map_err(|_| invalid(word.spelling))?;
        if let Some(value) = &next
            && !spec.write(self, value, word.change == Change::Reset)
        {
            return Err(self.untaken(&word, value));
        }
        if next.is_some() {
            self.window.wrapping.changed(
                spec.name,
                &mut self.window.view_options,
                init,
            );
        }
        let after = spec.read(self).unwrap_or_default();
        Ok(spec.feedback(&after, next.is_some() && before == after))
    }

    /// Apply a sequence of set words, stopping on the first invalid word.
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.set("wrap! so=3");
    /// assert_eq!(vim.said(), "wrap: on, scrolloff: 3");
    /// ```
    pub fn set(&mut self, args: &str) -> Effect {
        let rows: Result<Vec<_>, _> = args
            .split_whitespace()
            .filter_map(|word| {
                parse(word)
                    .transpose()
                    .map(|w| w.and_then(|w| self.apply_option(w, false)))
            })
            .collect();
        match rows {
            Ok(rows) => self.say(rows.join(", ")),
            Err(message) => {
                self.error(&message);
            }
        }
        Effect::Moved
    }

    /// Text cell contents under the canonical option name.
    ///
    /// ```
    /// let vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.shown("vi").as_deref(), Some("0\n"));
    /// ```
    #[must_use]
    pub fn shown(&self, name: &str) -> Option<String> {
        let spec = named(name).filter(|s| s.name == name)?;
        Some(format!("{}\n", spec.read(self)?))
    }
}

/// Canonical completions, with boolean negations and inversions.
///
/// ```
/// use reovim_plugin_vim::options;
/// assert_eq!(options("invwrap"), ["invwrap"]);
/// ```
#[must_use]
pub fn completions(word: &str) -> Vec<String> {
    if word.contains('=') {
        return [
            "output=bottom",
            "output=float",
            "explorer=side",
            "explorer=float",
            "explorer=window",
        ]
        .into_iter()
        .filter(|name| name.starts_with(word))
        .map(String::from)
        .collect();
    }
    ["", "no", "inv"]
        .into_iter()
        .flat_map(|prefix| {
            OPTIONS
                .iter()
                .filter(move |s| prefix.is_empty() || s.boolean())
                .map(move |s| format!("{prefix}{}", s.name))
        })
        .filter(|name| name.starts_with(word))
        .collect()
}

/// The previous value of one Vim option, retained during a preview.
///
/// ```
/// use reovim_kernel_interface::Rd;
/// use reovim_plugin_vim::{Vim, options::parse};
/// let mut vim = Vim::default();
/// vim.bind_window(Rd(1)).unwrap();
/// let word = parse("wrap").unwrap().unwrap();
/// let old = vim.opening_option(Rd(1), word.spec).unwrap();
/// vim.set("wrap nu");
/// let written = vim.opening_option(Rd(1), word.spec).unwrap();
/// vim.restore_option(old, written);
/// assert!(!vim.view_options().wrap && vim.view_options().number);
/// ```
pub struct Opening(Saved);

enum Saved {
    Search(fn(&mut Options) -> &mut bool, bool),
    Leader(String),
    Timeout(u32),
    Output(bool),
    Explorer(Option<&'static str>),
    View(alloc::boxed::Box<ViewOpening>),
}

struct ViewOpening {
    name: &'static str,
    view: &'static View,
    window: crate::Rd,
    buffer: Option<crate::Rd>,
    local: Values,
    defaults: Values,
    wrapping: Wrapping,
}

impl Opening {
    /// Keep outside changes made between two previews of this option.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// use reovim_plugin_vim::{Vim, options::parse};
    /// let mut vim = Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// let spec = parse("tm?").unwrap().unwrap().spec;
    /// let value = |v: &Vim| v.opening_option(Rd(1), spec).unwrap();
    /// let mut old = value(&vim);
    /// vim.set("tm=500");
    /// let last = value(&vim);
    /// vim.set("tm=200");
    /// old.keep_changes(&last, value(&vim));
    /// vim.set("tm=300");
    /// vim.restore_option(old, value(&vim));
    /// assert_eq!(vim.shown("timeoutlen").as_deref(), Some("200\n"));
    /// ```
    pub fn keep_changes(&mut self, last: &Self, live: Self) {
        match (&mut self.0, &last.0, live.0) {
            (
                Saved::Search(_, old),
                Saved::Search(_, last),
                Saved::Search(_, live),
            ) if *last != live => *old = live,
            (
                Saved::Timeout(old),
                Saved::Timeout(last),
                Saved::Timeout(live),
            ) if *last != live => *old = live,
            (
                Saved::Explorer(old),
                Saved::Explorer(last),
                Saved::Explorer(live),
            ) if *last != live => {
                *old = live;
            }
            (Saved::Output(old), Saved::Output(last), Saved::Output(live))
                if *last != live =>
            {
                *old = live;
            }
            (Saved::Leader(old), Saved::Leader(last), Saved::Leader(live))
                if *last != live =>
            {
                *old = live;
            }
            (Saved::View(old), Saved::View(last), Saved::View(live)) => {
                old.keep_changes(last, *live);
            }
            _ => (),
        }
    }
}

impl ViewOpening {
    fn keep_changes(&mut self, last: &Self, live: Self) {
        if self.buffer != live.buffer
            || !(self.view.same)(&last.local, &live.local)
        {
            self.buffer = live.buffer;
            self.local = live.local;
        }
        if !(self.view.same)(&last.defaults, &live.defaults) {
            self.defaults = live.defaults;
        }
        match self.name {
            "wrap" if live.wrapping.wrap != last.wrapping.wrap => {
                self.wrapping.wrap = live.wrapping.wrap;
            }
            "linebreak" if live.wrapping.words != last.wrapping.words => {
                self.wrapping.words = live.wrapping.words;
            }
            _ => (),
        }
    }
}

impl Vim {
    /// Capture one option before a preview write. See [`Opening`].
    ///
    /// # Errors
    /// Gone for an unknown window, Invalid for a Client option.
    pub fn opening_option(
        &self,
        window: crate::Rd,
        spec: &'static OptionSpec,
    ) -> Result<Opening, crate::Error> {
        let saved = match &spec.owner {
            Owner::Search(field) => {
                let mut options = self.search.options;
                Saved::Search(*field, *field(&mut options))
            }
            Owner::Explorer => Saved::Explorer(self.explorer_place),
            Owner::Output => Saved::Output(self.float_output),
            Owner::Timeout => Saved::Timeout(self.keymap.timeout_ms),
            Owner::Leader => Saved::Leader(self.keymap.leader.clone()),
            Owner::View(view) => {
                let target = self.retained_window(window)?;
                let mut local = Values::default();
                let mut defaults = Values::default();
                (view.inherit)(&target.view_options, &mut local);
                (view.inherit)(&self.view_defaults, &mut defaults);
                Saved::View(alloc::boxed::Box::new(ViewOpening {
                    name: spec.name,
                    view,
                    window,
                    buffer: target.buffer,
                    local,
                    defaults,
                    wrapping: target.wrapping,
                }))
            }
            Owner::Client(_) => return Err(crate::Error::Invalid),
        };
        Ok(Opening(saved))
    }

    /// Apply one parsed word to a retained window while a list has focus.
    ///
    /// ```
    /// use reovim_plugin_vim::options::parse;
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// let word = parse("wrap!").unwrap().unwrap();
    /// assert_eq!(vim.preview_option(Rd(1), word).unwrap().unwrap(),
    ///            "wrap: on");
    /// ```
    ///
    /// # Errors
    /// Gone if the preview window has closed, or a Vim diagnostic for an
    /// invalid option value.
    pub fn preview_option(
        &mut self,
        window: crate::Rd,
        word: Word<'_>,
    ) -> Result<Result<String, String>, crate::Error> {
        self.with_option_window(window, |vim| vim.apply_option(word, false))
    }

    /// Apply an init word to defaults while honoring the file in view.
    ///
    /// ```
    /// use reovim_plugin_vim::{Vim, options::parse};
    /// let mut vim = Vim::default();
    /// vim.init_option(parse("wrap").unwrap().unwrap()).unwrap();
    /// assert!(vim.view_options().wrap);
    /// ```
    ///
    /// # Errors
    /// The Vim diagnostic when the value is refused.
    pub fn init_option(&mut self, word: Word<'_>) -> Result<String, String> {
        self.apply_option(word, true)
    }

    /// Restore fields that still hold the preview's last write.
    /// Both snapshots belong to the same option. See [`Opening`].
    pub fn restore_option(&mut self, opening: Opening, written: Opening) {
        match (opening.0, written.0) {
            (Saved::Search(field, old), Saved::Search(_, last))
                if *field(&mut self.search.options) == last =>
            {
                *field(&mut self.search.options) = old;
            }
            (Saved::Explorer(old), Saved::Explorer(last))
                if self.explorer_place == last =>
            {
                self.explorer_place = old;
            }
            (Saved::Output(old), Saved::Output(last))
                if self.float_output == last =>
            {
                self.float_output = old;
            }
            (Saved::Timeout(old), Saved::Timeout(last))
                if self.keymap.timeout_ms == last =>
            {
                self.keymap.timeout_ms = old;
            }
            (Saved::Leader(old), Saved::Leader(last))
                if self.keymap.leader == last && old != last =>
            {
                self.keymap.leader = old;
                self.keymap.changed();
                self.refresh_held_binding();
            }
            (Saved::View(old), Saved::View(last)) => {
                self.restore_view(&old, &last);
            }
            _ => (),
        }
    }

    fn restore_view(&mut self, old: &ViewOpening, last: &ViewOpening) {
        if (old.view.same)(&last.defaults, &self.view_defaults) {
            (old.view.inherit)(&old.defaults, &mut self.view_defaults);
        }
        let _ = self.with_option_window(old.window, |v| {
            v.restore_local(old, last);
        });
    }

    fn restore_local(&mut self, old: &ViewOpening, last: &ViewOpening) {
        let view = old.view;
        let wrapping = &mut self.window.wrapping;
        match old.name {
            "wrap" if wrapping.wrap == last.wrapping.wrap => {
                wrapping.wrap = old.wrapping.wrap;
            }
            "linebreak" if wrapping.words == last.wrapping.words => {
                wrapping.words = old.wrapping.words;
            }
            _ => (),
        }
        if self.window.buffer == old.buffer
            && (view.same)(&self.window.view_options, &last.local)
        {
            let mut values = self.window.view_options.clone();
            (view.inherit)(&old.local, &mut values);
            self.restore_view_options(values);
        }
        if self.window.buffer == old.buffer {
            return;
        }
        if let Some(place) =
            old.buffer.and_then(|rd| self.window.remembered.get_mut(&rd))
            && (view.same)(&place.options, &last.local)
        {
            (view.inherit)(&old.local, &mut place.options);
        }
        if matches!(old.name, "wrap" | "linebreak") {
            self.window
                .wrapping
                .resolve(&mut self.window.view_options, &self.view_defaults);
        }
    }

    fn restore_view_options(&mut self, values: Values) {
        let old = &self.window.view_options;
        if old == &values {
            return;
        }
        let method = old.foldmethod != values.foldmethod;
        let folds = method
            || old.foldlevel != values.foldlevel
            || old.tabstop != values.tabstop
            || old.shiftwidth != values.shiftwidth
            || old.foldignore != values.foldignore;
        self.window.view_options = values;
        self.window.want = self.wanted();
        self.window.row_top = None;
        self.reflowed();
        if folds {
            self.fold_settings_changed(method);
        }
    }
}
