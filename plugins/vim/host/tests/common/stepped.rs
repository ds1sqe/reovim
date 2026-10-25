//! The same off-frame service ticks as the native owner loop.

use std::{
    ops::{Deref, DerefMut},
    rc::Rc,
};

use reovim_client::Host;
use reovim_client_api::notation::keys;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::ModuleId;
use reovim_plugin_fipe::Fipe;
use reovim_plugin_notebook::Notebook;
use reovim_plugin_vim_host::Editor;

pub struct Owner {
    host: Rc<Host>,
    fipe: Rc<Fipe>,
    fipe_module: ModuleId,
    notebook: Rc<Notebook>,
    notebook_module: ModuleId,
    editor: Rc<Editor>,
}

impl Owner {
    pub fn new(host: Rc<Host>, editor: Rc<Editor>) -> Self {
        host.unload("fipe").unwrap();
        let fipe = Fipe::new();
        let booted = fipe.booted();
        let fipe_module =
            host.load("fipe", booted.module, booted.drivers).unwrap();
        let notebook = Notebook::new();
        let booted = notebook.booted();
        let notebook_module =
            host.load("notebook", booted.module, booted.drivers).unwrap();
        Self { host, fipe, fipe_module, notebook, notebook_module, editor }
    }

    pub fn tick(&self) {
        self.fipe.tick(&self.host.calls(self.fipe_module), || true).unwrap();
        self.notebook.tick(&self.host.calls(self.notebook_module));
        self.editor.notebook_completed(&self.host.own());
    }

    pub const fn with(self, tui: Tui) -> Stepped {
        Stepped { owner: self, tui }
    }
}

pub struct Stepped {
    owner: Owner,
    tui: Tui,
}

impl Deref for Stepped {
    type Target = Tui;
    fn deref(&self) -> &Tui {
        &self.tui
    }
}

impl DerefMut for Stepped {
    fn deref_mut(&mut self) -> &mut Tui {
        &mut self.tui
    }
}

pub fn typed(tui: &mut Stepped, text: &str) -> Step {
    let mut step = Step::Same;
    for key in keys(text).unwrap() {
        step = tui.tui.key(key).unwrap();
        if !matches!(step, Step::Quit(_)) {
            settled(tui);
        }
    }
    step
}

fn settled(tui: &mut Stepped) {
    for _ in 0..20 {
        tui.owner.tick();
        tui.tui.tick().unwrap();
    }
}
