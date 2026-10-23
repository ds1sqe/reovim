//! Client-owned load and unload providers under `/self/bin`.
//!
//! Native modules use the host's loader or link. Fipe files use the
//! declared executor and retain the calling surface's Session.

use alloc::boxed::Box;
use alloc::rc::{Rc, Weak};
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Hash, Rd, Reply,
    Rights,
};
use reovim_sdk::{cell, ops};

use crate::host::{Host, SELF, refused};

reovim_sdk::declare! {
    pub use crate::bin::LoadResult;
    api load ver 1 {
        1 value(request: Request) -> LoadResult: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { local: bool, path: utf8(512) }
}

reovim_sdk::declare! {
    api unload ver 1 {
        1 value(request: Request) -> (): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { local: bool, name: utf8(64) }
}

/// The one Driver, which is the Client's own: both names are served by
/// it, and so is every output cell.
const DRIVER: DriverId = DriverId(0);

/// The rd each name is served at, as coreutils' are: a Container, so a
/// run's output cell goes under it, and READ, so a caller may hold the
/// right `run` asks for.
const NODE: Flags = Flags::READ.union(Flags::CONTAINER);

/// What is registered under `/self/bin`, in the order of [`decls`].
const NAMES: [&str; 2] = ["load", "unload"];

/// What reads the Module in a `.rvm` file: the name it is loaded under
/// and what was built.
pub type Read = Box<dyn Fn(&str) -> Result<(String, Booted), Error>>;

/// The `.rvm` files of the machine the Client runs on, as the closure
/// the app injects.
///
/// The Client links no host crate, so a file is reached this way, as
/// the clipboard's machine is.
pub struct Rvm(Read);

impl Rvm {
    /// One over `read`.
    #[must_use]
    pub const fn new(read: Read) -> Self {
        Self(read)
    }

    /// A Client that was given no files: `Unsupported`, which is what
    /// `-l` then answers.
    #[must_use]
    pub fn none() -> Self {
        Self::new(Box::new(|_| Err(Error::Unsupported)))
    }
}

/// The Client's own Driver: the Host it speaks for and the files
/// behind `load -l`.
pub struct Bin {
    /// The Host holds this Driver, so this holds the Host weakly and
    /// the pair frees with the Client.
    host: Weak<Host>,
    rvm: Rvm,
    hashes: [Hash; 2],
}

/// `load` and `unload` under `/self/bin`, served by `host`.
///
/// `rvm` is how a `.rvm` file is read, [`Rvm::none`] for a Client that
/// was given none.
///
/// # Errors
/// `Invalid` when `/self/bin` is not there; otherwise as
/// `Calls::register` and `Calls::report`.
pub fn boot(host: &Rc<Host>, rvm: Rvm) -> Result<(), Error> {
    let bin = Rc::new(Bin::new(host, rvm));
    host.serves(bin);
    let ctx = host.own();
    let at = ops::lookup(&ctx, SELF, "bin")?;
    for (name, decl) in NAMES.iter().zip(&decls()) {
        let rd = ctx.register(DRIVER, at, Some(name))?;
        ctx.report(rd, NODE, core::slice::from_ref(decl))?;
    }
    Ok(())
}

/// One declaration per name of [`NAMES`], in its order.
fn decls() -> [Decl; 2] {
    [load::decl(), unload::decl()]
}

impl Bin {
    fn new(host: &Rc<Host>, rvm: Rvm) -> Self {
        Self {
            host: Rc::downgrade(host),
            rvm,
            hashes: decls().each_ref().map(Decl::hash),
        }
    }

    /// The Host, while the Client it belongs to is still there.
    fn host(&self) -> Result<Rc<Host>, Error> {
        self.host.upgrade().ok_or(Error::Gone)
    }

    fn script_result(
        ctx: &dyn Calls,
        path: &str,
        surface: String,
    ) -> Result<reovim_client_api::exec::LineResult, Error> {
        use reovim_client_api::exec;
        let cli = ops::lookup(ctx, SELF, "fipe")
            .and_then(|cli| ops::lookup(ctx, cli, "exec"))
            .map_err(|_| Error::Unsupported)?;
        if !ops::info(ctx, cli)?.apis.contains(&exec::hash()) {
            return Err(Error::Unsupported);
        }
        let output = ops::call(
            ctx,
            cli,
            exec::hash(),
            &exec::decl().methods[0],
            reovim_sdk::encode(&exec::File { surface, path: path.into() }),
        )?;
        let output: Rd = reovim_sdk::decode(&output)?;
        reovim_sdk::decode(&ops::bytes(ctx, output)?)
    }
}

impl load::Api for Bin {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: load::Request,
    ) -> Result<LoadResult, Error> {
        if script_path(request.args.local, &request.args.path) {
            let surface =
                cell::resolve(ctx, crate::client::ROOT, &request.surface)?;
            let cwd = reovim_sdk::env::get(ctx, surface, "cwd")?
                .unwrap_or_else(|| "/".into());
            let cwd = cell::resolve(ctx, crate::client::ROOT, &cwd)?;
            cell::resolve(ctx, crate::client::ROOT, "/self/fipe/exec")
                .map_err(|_| Error::Unsupported)?;
            let target = cell::resolve(ctx, cwd, &request.args.path)?;
            let path = ops::where_is(ctx, target)?;
            return Self::script_result(ctx, &path, request.surface)
                .map(|result| loaded_result(&result));
        }
        self.install(&request.args)?;
        Ok(LoadResult::Ok)
    }
}

impl unload::Api for Bin {
    fn value(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: unload::Request,
    ) -> Result<(), Error> {
        self.remove(&request.args)
    }
}

impl Bin {
    fn install(&self, args: &load::Input) -> Result<(), Error> {
        if args.path.is_empty() {
            return Err(Error::Invalid);
        }
        let host = self.host()?;
        if args.local {
            let (name, booted) = (self.rvm.0)(&args.path)?;
            host.load(&name, booted.module, booted.drivers)?;
        } else {
            host.wire().load(&args.path).map_err(|f| refused(&f))?;
        }
        Ok(())
    }
    fn remove(&self, args: &unload::Input) -> Result<(), Error> {
        if args.name.is_empty() {
            return Err(Error::Invalid);
        }
        let host = self.host()?;
        if args.local {
            host.unload(&args.name)?;
        } else {
            host.wire().unload(&args.name).map_err(|f| refused(&f))?;
        }
        Ok(())
    }
}

impl Driver for Bin {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    /// The api the Host checked the rd offers says which run this is;
    /// the rd called on is the one the output cell goes under.
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let [load, unload] = self.hashes;
        let rd = Rd(h);
        let ran = match api {
            a if a == load => load::dispatch(self, ctx, rd, number, input),
            a if a == unload => unload::dispatch(self, ctx, rd, number, input),
            _ => Err(Error::Unsupported),
        };
        ran.into()
    }
}

fn script_path(local: bool, path: &str) -> bool {
    local
        && path
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("fipe"))
}

fn loaded_result(result: &reovim_client_api::exec::LineResult) -> LoadResult {
    if result.tier == 0 {
        return LoadResult::Ok;
    }
    let mut message = String::from_utf8_lossy(&result.output).into_owned();
    message.push_str(&result.diagnostics);
    message.push_str(&result.fault);
    LoadResult::Err(message)
}

/// A load's success or the script service's own diagnostic.
///
/// ```
/// use reovim_client::bin::LoadResult;
/// let result = LoadResult::Err("not installed".into());
/// if let LoadResult::Err(message) = result {
///     assert_eq!(message, "not installed");
/// }
/// ```
#[derive(Debug)]
pub enum LoadResult {
    /// The module was installed.
    Ok,
    /// Checking, execution, or installation refused the module.
    Err(String),
}

impl reovim_sdk::Typed for LoadResult {
    fn ty() -> reovim_kernel_interface::Ty {
        use reovim_kernel_interface::{Field, Ty};
        Ty::Choice(
            "Result".into(),
            alloc::vec![
                Field { name: "Ok".into(), ty: Ty::Unit },
                Field { name: "Err".into(), ty: Ty::Utf8(4 * 1024 * 1024) },
            ],
        )
    }
}

impl reovim_sdk::Encode for LoadResult {
    fn encode(&self, output: &mut Vec<u8>) {
        match self {
            Self::Ok => output.push(0),
            Self::Err(message) => {
                output.push(1);
                reovim_sdk::Encode::encode(message, output);
            }
        }
    }
}

impl reovim_sdk::Decode for LoadResult {
    fn decode(reader: &mut reovim_sdk::Reader<'_>) -> Option<Self> {
        match reader.u8()? {
            0 => Some(Self::Ok),
            1 => Some(Self::Err(reovim_sdk::Decode::decode(reader)?)),
            _ => None,
        }
    }
}
