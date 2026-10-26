//! Git's program grant is separate from Client clipboard authority.

mod transaction;

use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

use reovim_host::{
    process::{Program, Service},
    wake,
};
use reovim_kernel_interface::Booted;

pub fn boot(
    root: &str,
    directory: reovim_fs_api::Directory,
    wake: Option<wake::Sender>,
) -> Booted {
    let mut environment: Vec<_> = ["HOME", "XDG_CONFIG_HOME", "PATH"]
        .into_iter()
        .filter_map(|key| {
            std::env::var_os(key).map(|value| {
                (key.as_bytes().to_vec(), value.as_os_str().as_bytes().to_vec())
            })
        })
        .collect();
    environment.push((b"LC_ALL".to_vec(), b"C".to_vec()));
    environment.push((b"GIT_TERMINAL_PROMPT".to_vec(), b"0".to_vec()));
    let program = Program {
        name: "git".into(),
        executable: crate::clipboard::executable("git")
            .unwrap_or_else(|| b"/usr/bin/git".to_vec()),
        directories: vec![root.as_bytes().to_vec()],
        environment,
        override_keys: vec![b"GIT_CEILING_DIRECTORIES".to_vec()],
        capture_stdout: true,
        capture_stderr: true,
        deadline_ms: 30000,
    };
    let index = Rc::new(transaction::Index {
        root: root.as_bytes().to_vec(),
        program: program.clone(),
        wake: wake.clone(),
    });
    let checkout = Rc::new(transaction::Checkout {
        root: root.as_bytes().to_vec(),
        program: program.clone(),
        wake: wake.clone(),
    });
    let process = Rc::new(Service::new("module.git", vec![program], wake));
    reovim_module_git::within(
        process,
        directory,
        index,
        checkout,
        root.as_bytes().to_vec(),
    )
}
