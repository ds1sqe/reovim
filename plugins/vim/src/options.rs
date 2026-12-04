//! Vim's option vocabulary and the words accepted by `:set`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::Values;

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
    OptionSpec {
        name: "leader",
        short: "",
        kind: Kind::Value,
        owner: Owner::Leader,
    },
    flag!("number", "nu", number),
    flag!("relativenumber", "rnu", relativenumber),
    flag!("wrap", "", wrap),
    flag!("linebreak", "lbr", break_words),
    flag!("breakindent", "bri", align_continuations),
    value!("showbreak", "sbr", continuation_mark, set_showbreak),
    flag!("cursorline", "cul", cursorline),
    flag!("indentguides", "", indentguides),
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
    client("showtabline", "stal", Kind::Value, "1"),
    client("colorscheme", "", Kind::Presets("/self/dev/theme"), "default"),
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
            Owner::Leader => Some(vim.keymap.leader.clone()),
            Owner::Client(_) => None,
        }
    }

    fn default_value(&self) -> String {
        match &self.owner {
            Owner::View(view) => (view.read)(&Values::default()),
            Owner::Search(field) => bit(*field(&mut Options::default())).into(),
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
            Owner::Leader if vim.keymap.read(value).is_some() => {
                vim.keymap.leader = value.into();
                vim.keymap.revision = vim.keymap.revision.wrapping_add(1);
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
            return Err(invalid(word.spelling));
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

    /// Text facts for window-local settings. Session options have no
    /// window-local fact.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.window_shown(Rd(1), "wrap").unwrap().as_deref(),
    ///            Some("0\n"));
    /// ```
    ///
    /// # Errors
    /// Gone when the window is no longer attached.
    pub fn window_shown(
        &self,
        window: crate::Rd,
        name: &str,
    ) -> Result<Option<String>, crate::Error> {
        let values = self.window_options(window)?;
        let Some(spec) = named(name).filter(|s| s.name == name) else {
            return Ok(None);
        };
        if let Owner::View(view) = &spec.owner {
            return Ok(Some(format!("{}\n", (view.read)(values))));
        }
        Ok(None)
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

/// Vim-owned settings retained when a preview starts.
///
/// ```
/// use reovim_kernel_interface::Rd;
/// let mut vim = reovim_plugin_vim::Vim::default();
/// vim.bind_window(Rd(1)).unwrap();
/// let opening = vim.opening_options(Rd(1)).unwrap();
/// vim.set("wrap");
/// vim.restore_options(opening);
/// assert!(!vim.view_options().wrap);
/// ```
pub struct Opening {
    window: crate::Rd,
    buffer: Option<crate::Rd>,
    view: Values,
    wrapping: Wrapping,
    defaults: Values,
    search: Options,
    leader: String,
}

impl Vim {
    /// Capture the target window and its inherited defaults. See [`Opening`].
    ///
    /// # Errors
    /// Gone if the window is no longer attached.
    pub fn opening_options(
        &self,
        window: crate::Rd,
    ) -> Result<Opening, crate::Error> {
        let target = self.retained_window(window)?;
        Ok(Opening {
            window,
            buffer: target.buffer,
            view: target.view_options.clone(),
            wrapping: target.wrapping,
            defaults: self.view_defaults.clone(),
            search: self.search.options,
            leader: self.keymap.leader.clone(),
        })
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

    /// Restore the defaults and surviving window as in [`Opening`].
    pub fn restore_options(&mut self, opening: Opening) {
        self.search.options = opening.search;
        if self.keymap.leader != opening.leader {
            self.keymap.leader = opening.leader;
            self.keymap.revision = self.keymap.revision.wrapping_add(1);
        }
        self.view_defaults = opening.defaults;
        let _ = self.with_option_window(opening.window, |vim| {
            vim.window.wrapping.wrap = opening.wrapping.wrap;
            vim.window.wrapping.words = opening.wrapping.words;
            vim.restore_buffer_options(opening.buffer, opening.view);
        });
    }

    fn restore_buffer_options(
        &mut self,
        buffer: Option<crate::Rd>,
        view: Values,
    ) {
        if self.window.buffer == buffer {
            self.restore_view_options(view);
            return;
        }
        self.window
            .wrapping
            .resolve(&mut self.window.view_options, &self.view_defaults);
        if let Some(place) =
            buffer.and_then(|rd| self.window.remembered.get_mut(&rd))
        {
            place.options = view;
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
