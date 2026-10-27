//! Directory Search facade; piped grep remains a separate typed byte filter.

use crate::{Coreutils, directory::Directory};
use reovim_kernel_interface::{Calls, Error, Flags, Rd};
use reovim_sdk::cell;

reovim_sdk::declare! {
    api grep_dir ver 1 {
        1 value(request: Request) -> Rd: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { pattern: utf8(1024), directory: utf8(4096), files: bool }
}

pub(crate) use grep_dir::{decl, dispatch};

impl grep_dir::Api for Coreutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: grep_dir::Request,
    ) -> Result<Rd, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        let root = cell::resolve(ctx, cwd, &request.args.directory)?;
        if !reovim_sdk::ops::info(ctx, root)?.flags.contains(Flags::CONTAINER) {
            return Err(Error::Unsupported);
        }
        let directory = Directory::new(
            ctx,
            root,
            &request.args.pattern,
            request.args.files,
        )?;
        self.streams.create(ctx, rd, directory)
    }
}
