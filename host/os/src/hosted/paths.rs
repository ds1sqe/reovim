//! The working directory and names as the system resolves them.
use std::path::PathBuf;

use alloc::string::String;

use crate::Error;

fn text(path: PathBuf) -> Result<String, Error> {
    path.into_os_string().into_string().map_err(|_| Error::Io)
}

pub fn work() -> Result<String, Error> {
    text(std::env::current_dir()?)
}

pub fn resolved(path: &str) -> Result<String, Error> {
    text(std::fs::canonicalize(path)?)
}
