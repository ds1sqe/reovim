//! Optional installed syntax payload. Parser discovery stays in the module.

use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;

use reovim_client::Rights;
use reovim_kernel_interface::Error;
use reovim_kernel_runtime::{Kernel, Loader};

use crate::local::Local;
use crate::server::Files;

fn location(
    module: Option<OsString>,
    data: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(path) = module.filter(|value| !value.is_empty()) {
        return Some(path.into());
    }
    let root =
        data.filter(|value| !value.is_empty()).map(PathBuf::from).or_else(
            || home.map(|path| PathBuf::from(path).join(".local/share")),
        )?;
    Some(root.join("reovim/lib/syntax.rvm"))
}

/// Load the optional installed payload before Clients open their Buffers.
pub fn load(kernel: &Rc<Kernel>, wake: Option<reovim_host::wake::Sender>) {
    let path = location(
        std::env::var_os("REOVIM_SYNTAX_MODULE"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
    );
    let Some(path) = path else { return };
    load_path(kernel, &path, wake);
}

fn load_path(
    kernel: &Rc<Kernel>,
    path: &std::path::Path,
    wake: Option<reovim_host::wake::Sender>,
) {
    if let Err(error) = installed(kernel, path, wake) {
        warn(
            kernel,
            &format!("<4>syntax: module {}: {error:?}", path.display()),
        );
    }
}

fn installed(
    kernel: &Kernel,
    path: &std::path::Path,
    wake: Option<reovim_host::wake::Sender>,
) -> Result<(), Error> {
    match path.try_exists() {
        Ok(false) => return Ok(()),
        Err(_) => return Err(Error::Denied),
        Ok(true) => {}
    }
    let path = path.to_str().ok_or(Error::Invalid)?;
    Files { wake }.load(kernel, path)
}

fn warn(kernel: &Rc<Kernel>, text: &str) {
    let Ok(mut client) = Local::client(kernel, None) else { return };
    let Ok(rd) = client.resolve("/sys/log") else { return };
    let Ok(h) = client.open(rd, Rights::WRITE) else { return };
    let _ = client.write(h, 0, text.as_bytes().to_vec());
    let _ = client.close(h);
}

#[test]
fn installed_location_follows_the_data_directory() {
    let path = |name: &str| Some(OsString::from(name));
    assert_eq!(
        location(path("/override"), path("/data"), path("/home")),
        Some(PathBuf::from("/override"))
    );
    assert_eq!(
        location(None, path("/data"), path("/home")),
        Some(PathBuf::from("/data/reovim/lib/syntax.rvm"))
    );
    assert_eq!(
        location(None, path(""), path("/home")),
        Some(PathBuf::from("/home/.local/share/reovim/lib/syntax.rvm"))
    );
    assert_eq!(location(None, None, None), None);
}

#[test]
fn absent_payload_is_silent_and_invalid_payload_warns_once() {
    use reovim_kernel_runtime::{Heap, Limits};
    let kernel = Rc::new(Kernel::new(|| 0, Heap::default, Limits::default()));
    let dir = std::env::temp_dir()
        .join(format!("reovim-invalid-syntax-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("syntax.rvm");
    let mut client = Local::client(&kernel, None).unwrap();
    let rd = client.resolve("/sys/log").unwrap();
    let h = client.open(rd, Rights::READ).unwrap();
    load_path(&kernel, &path, None);
    assert!(
        reovim_sdk::log::parse(&client.read(h, 1, 65536).unwrap())
            .iter()
            .all(|entry| entry.level != 4)
    );
    std::fs::write(&path, b"not a native payload").unwrap();
    load_path(&kernel, &path, None);
    let entries = reovim_sdk::log::parse(&client.read(h, 1, 65536).unwrap());
    let warnings: Vec<_> =
        entries.iter().filter(|entry| entry.level == 4).collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].text().starts_with("syntax: module "));
    client.close(h).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
