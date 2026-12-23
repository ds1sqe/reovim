use super::Kind;

/// Shape of one path. `mtime` is in the backend's own units; compare,
/// do not interpret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stat {
    pub kind: Kind,
    pub len: u64,
    pub mtime: u64,
    /// Native device and file number, comparable across observations.
    ///
    /// ```no_run
    /// let file = reovim_host::fs::stat("note")?;
    /// let alias = reovim_host::fs::stat("./note")?;
    /// assert_eq!(file.identity, alias.identity);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    pub identity: (u64, u64),
    /// Whether the process lacks write access to this path.
    ///
    /// ```no_run
    /// // Given a file this process can read but cannot write:
    /// assert!(reovim_host::fs::stat("locked")?.read_only);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    pub read_only: bool,
    /// Directory permission stamp. A change calls for a fresh listing,
    /// whose result alone determines whether the directory can be read.
    /// Files always carry zero.
    ///
    /// ```no_run
    /// assert_eq!(reovim_host::fs::stat("note")?.directory_mode, 0);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    pub directory_mode: u32,
}

impl Stat {
    /// Whether both describe one file with the same bytes, as far as its
    /// number, size and time tell. A new mode of a file is no change; that
    /// of a directory can change its listing without moving the time.
    ///
    /// ```no_run
    /// let before = reovim_host::fs::stat("note")?;
    /// reovim_host::fs::replace("note", b"other")?;
    /// assert!(!before.same_content(&reovim_host::fs::stat("note")?));
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    #[must_use]
    pub fn same_content(&self, other: &Self) -> bool {
        let content =
            |s: &Self| (s.identity, s.kind, s.len, s.mtime, s.directory_mode);
        content(self) == content(other)
    }
}
