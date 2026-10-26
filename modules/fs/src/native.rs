//! Native pathname translation stays with the filesystem grant owner.
use super::{Fs, fs_native};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Rd};

impl fs_native::Api for Fs {
    fn lookup(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: String,
    ) -> Result<Rd, Error> {
        let (base, directory) = self.path(rd)?;
        if base != self.root || !directory {
            return Err(Error::Denied);
        }
        let root = normalized(&base)?;
        let path = normalized(&path)?;
        let suffix = path.strip_prefix(root.as_slice()).ok_or(Error::Denied)?;
        let mut at = rd;
        for name in suffix {
            at = self.child(ctx, at, name)?;
        }
        Ok(at)
    }
}

fn normalized(path: &str) -> Result<Vec<&str>, Error> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err(Error::Invalid);
    }
    let mut parts = Vec::new();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or(Error::Denied)?;
            }
            name => parts.push(name),
        }
    }
    Ok(parts)
}
