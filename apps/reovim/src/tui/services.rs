//! The background services the terminal loop ticks between keys.

use std::time::{Duration, Instant};

use super::{Editor, Host, Rc, Served, Tui};

pub(super) struct Services {
    pub(super) git: Rc<reovim_plugin_git::Git>,
    pub(super) git_module: reovim_kernel_interface::ModuleId,
    pub(super) diagnostics: Rc<reovim_plugin_diagnostics::Diagnostics>,
    pub(super) diagnostic_module: reovim_kernel_interface::ModuleId,
    pub(super) fipe: Rc<reovim_plugin_fipe::Fipe>,
    pub(super) fipe_module: reovim_kernel_interface::ModuleId,
    pub(super) notebook: Rc<reovim_plugin_notebook::Notebook>,
    pub(super) notebook_module: reovim_kernel_interface::ModuleId,
}

impl Services {
    /// One tick of each. They wait while a queued request has the link,
    /// which would refuse theirs and put that on the command row.
    pub(super) fn background(&self, tui: &mut Tui, host: &Host) {
        if host.wire().owned_waiting() {
            return;
        }
        let git = self.git.tick(
            &host.calls(self.git_module),
            reovim_host::clock::monotonic(),
        );
        #[cfg(test)]
        super::history_tests::background_worked();
        tui.service("discover Git presentations", git);
        let diagnostics = self.diagnostics.tick(
            &host.calls(self.diagnostic_module),
            reovim_host::clock::monotonic(),
        );
        tui.service("check diagnostics", diagnostics);
    }
}

/// What a remote asked of this Client's tree, answered between two
/// frames: one op where a key waits for its frame, else for a moment.
/// When that was, if anything was asked.
pub(super) fn answer(host: &Host, key: bool) -> Option<Instant> {
    const SLICE: Duration = Duration::from_millis(4);
    let began = Instant::now();
    let ran = host.serve_while(|| !key && began.elapsed() < SLICE);
    #[cfg(test)]
    super::history_tests::turn_ends();
    (ran > 0).then(Instant::now)
}

pub(super) fn editor(
    init: Option<String>,
    home: Option<String>,
    links: Option<Served>,
) -> Rc<Editor> {
    let editor = init.map_or_else(Editor::new, Editor::with_init);
    editor.set_home_directory(home);
    editor.set_host_name(reovim_host::dirs::host().ok());
    editor.observe_startup(crate::startup::observer());
    editor.hold_init(true);
    // Long work goes on between frames, each as long as one at 60 a second.
    editor.slice_after(16_000_000);
    // Only a local writer can wake the terminal with its result.
    editor.poll_writes(links.is_none());
    editor.runs_server(links.is_some());
    editor
}

#[cfg(test)]
mod write_tests;
