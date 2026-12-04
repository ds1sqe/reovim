//! Filename rules shared by syntax views and reference copies.
//!
//! Literal extensions from Neovim v0.12.6 runtime/lua/vim/filetype.lua
//! (Apache-2.0), restricted to modules/syntax/parsers.tsv. Filetypes sh,
//! cs, tex and React map to their parser names. Content-sensitive c, h,
//! cpp, cc, sh, bash, md, markdown, html, htm, shtml, tex, ts and js
//! use extension-only policy;
//! fipe is the local addition. Embedded grammars have no file extension.

/// Syntax language selected for a source filename, before parser discovery.
///
/// ```
/// use reovim_client_api::filetypes::language;
/// assert_eq!(language("a.md"), Some("markdown"));
/// ```
#[must_use]
pub fn language(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1;
    EXTENSIONS
        .iter()
        .find_map(|&(ext, lang)| (ext == extension).then_some(lang))
}

/// Whether a window should use prose wrapping for this filename.
///
/// ```
/// use reovim_client_api::filetypes::prose;
/// assert!(prose(".git/COMMIT_EDITMSG"));
/// assert!(prose("plan.markdown"));
/// assert!(!prose("main.rs"));
/// ```
#[must_use]
pub fn prose(name: &str) -> bool {
    let basename = name.rsplit('/').next().unwrap_or(name);
    language(basename) == Some("markdown")
        || matches!(
            basename,
            "COMMIT_EDITMSG"
                | "MERGE_MSG"
                | "TAG_EDITMSG"
                | "NOTES_EDITMSG"
                | "EDIT_DESCRIPTION"
        )
}

const EXTENSIONS: &[(&str, &str)] = &[
    ("C", "cpp"),
    ("H", "cpp"),
    ("aux", "latex"),
    ("bash", "bash"),
    ("bbl", "latex"),
    ("bbx", "latex"),
    ("bd", "json"),
    ("bda", "json"),
    ("beamer", "latex"),
    ("brf", "latex"),
    ("c", "c"),
    ("c++", "cpp"),
    ("c++m", "cpp"),
    ("cake", "c_sharp"),
    ("cbx", "latex"),
    ("cc", "cpp"),
    ("ccm", "cpp"),
    ("cjs", "javascript"),
    ("clo", "latex"),
    ("cmake", "cmake"),
    ("cpp", "cpp"),
    ("cppm", "cpp"),
    ("cps", "json"),
    ("cs", "c_sharp"),
    ("css", "css"),
    ("csx", "c_sharp"),
    ("ctp", "php"),
    ("cts", "typescript"),
    ("cxx", "cpp"),
    ("cxxm", "cpp"),
    ("diff", "diff"),
    ("dtx", "latex"),
    ("epro", "c"),
    ("eps_tex", "latex"),
    ("es", "javascript"),
    ("eyaml", "yaml"),
    ("fipe", "fipe"),
    ("fish", "fish"),
    ("geojson", "json"),
    ("go", "go"),
    ("gql", "graphql"),
    ("graphql", "graphql"),
    ("graphqls", "graphql"),
    ("h", "c"),
    ("hh", "cpp"),
    ("hpp", "cpp"),
    ("htm", "html"),
    ("html", "html"),
    ("http", "http"),
    ("hxx", "cpp"),
    ("ind", "latex"),
    ("inl", "cpp"),
    ("ins", "latex"),
    ("ipp", "cpp"),
    ("ipy", "python"),
    ("ipynb", "json"),
    ("ixx", "cpp"),
    ("jav", "java"),
    ("java", "java"),
    ("javascript", "javascript"),
    ("js", "javascript"),
    ("jsh", "java"),
    ("jsm", "javascript"),
    ("json", "json"),
    ("json-patch", "json"),
    ("json5", "json5"),
    ("jsonp", "json"),
    ("jsx", "javascript"),
    ("jupyterlab-settings", "json"),
    ("kyaml", "yaml"),
    ("kyml", "yaml"),
    ("la", "bash"),
    ("lai", "bash"),
    ("latex", "latex"),
    ("lo", "bash"),
    ("loe", "latex"),
    ("lof", "latex"),
    ("ltx", "latex"),
    ("lua", "lua"),
    ("markdown", "markdown"),
    ("mcmeta", "json"),
    ("md", "markdown"),
    ("mdd", "bash"),
    ("mdh", "c"),
    ("mjs", "javascript"),
    ("moc", "cpp"),
    ("mplstyle", "yaml"),
    ("mpp", "cpp"),
    ("mts", "typescript"),
    ("nav", "latex"),
    ("ninja", "ninja"),
    ("nix", "nix"),
    ("nlo", "latex"),
    ("nls", "latex"),
    ("nse", "lua"),
    ("pdf_tex", "latex"),
    ("pgf", "latex"),
    ("php", "php"),
    ("php0", "php"),
    ("php1", "php"),
    ("php2", "php"),
    ("php3", "php"),
    ("php4", "php"),
    ("php5", "php"),
    ("php6", "php"),
    ("php7", "php"),
    ("php8", "php"),
    ("php9", "php"),
    ("phpt", "php"),
    ("phtml", "php"),
    ("pkb", "sql"),
    ("pks", "sql"),
    ("prettierignore", "gitignore"),
    ("ptl", "python"),
    ("py", "python"),
    ("pygstyle", "latex"),
    ("pygtex", "latex"),
    ("pyi", "python"),
    ("pyw", "python"),
    ("qc", "c"),
    ("rej", "diff"),
    ("rockspec", "lua"),
    ("rs", "rust"),
    ("scss", "scss"),
    ("sh", "bash"),
    ("shtml", "html"),
    ("slnf", "json"),
    ("sty", "latex"),
    ("sublime-project", "json"),
    ("sublime-settings", "json"),
    ("sublime-workspace", "json"),
    ("svelte", "svelte"),
    ("tape", "vhs"),
    ("tcc", "cpp"),
    ("tex", "latex"),
    ("theme", "php"),
    ("thm", "latex"),
    ("tikz", "latex"),
    ("tl", "teal"),
    ("tlh", "cpp"),
    ("tlu", "lua"),
    ("toml", "toml"),
    ("ts", "typescript"),
    ("tsx", "tsx"),
    ("tyb", "sql"),
    ("tyc", "sql"),
    ("vim", "vim"),
    ("vrb", "latex"),
    ("vue", "vue"),
    ("webmanifest", "json"),
    ("wgsl", "wgsl"),
    ("xci", "json"),
    ("yaml", "yaml"),
    ("yml", "yaml"),
];
