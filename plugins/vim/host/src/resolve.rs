use alloc::format;
use reovim_client_api::resolver::{self, Input, Outcome};
use reovim_kernel_interface::{Calls, Error, Hash, Method, Rd};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

pub const SOURCE: &str = include_str!("../../resolve/insert.fipe");

#[derive(Clone)]
pub struct Resolver {
    rd: Rd,
    api: Hash,
    method: Method,
}

impl Resolver {
    pub fn call(
        &self,
        ctx: &dyn Calls,
        input: &Input,
    ) -> Result<Outcome, Error> {
        let bytes =
            ops::call(ctx, self.rd, self.api, &self.method, encode(input));
        let outcome = bytes.and_then(|bytes| decode(&bytes))?;
        if let Outcome::Insert(scalar) = &outcome
            && u32::try_from(*scalar).ok().and_then(char::from_u32).is_none()
        {
            log(
                ctx,
                &format!("insert resolver: invalid Unicode scalar {scalar}"),
            )?;
            return Ok(Outcome::Nothing);
        }
        Ok(outcome)
    }
}

pub fn load(ctx: &dyn Calls) -> Option<Resolver> {
    let result = loaded(ctx);
    match result {
        Ok(resolver) => resolver,
        Err(error) => {
            let _ = log(ctx, &format!("insert resolver: {error:?}"));
            None
        }
    }
}

fn loaded(ctx: &dyn Calls) -> Result<Option<Resolver>, Error> {
    let Ok(exec) = cell::resolve(ctx, ROOT, "/self/fipe/exec") else {
        return Ok(None);
    };
    if cell::resolve(ctx, ROOT, "/self/insert/resolve").is_err() {
        let declaration = reovim_client_api::exec::decl();
        let output = ops::call(
            ctx,
            exec,
            declaration.hash(),
            &declaration.methods[0],
            encode(&reovim_client_api::exec::File {
                surface: "/self/vim".into(),
                path: "/self/vim/resolve/insert.fipe".into(),
            }),
        )?;
        let output: Rd = decode(&output)?;
        let result: reovim_client_api::exec::LineResult =
            decode(&ops::bytes(ctx, output)?)?;
        if result.tier != 0 {
            let message = format!(
                "{}{}{}",
                alloc::string::String::from_utf8_lossy(&result.output),
                result.diagnostics,
                result.fault
            );
            log(ctx, &message)?;
            return Ok(None);
        }
    }
    let Ok(rd) = cell::resolve(ctx, ROOT, "/self/insert/resolve") else {
        return Ok(None);
    };
    let (api, method) = ops::method(ctx, rd, "call")?;
    let contract = resolver::decl();
    let expected = &contract.methods[0];
    if method.input != expected.input || method.output != expected.output {
        return Err(Error::Invalid);
    }
    Ok(Some(Resolver { rd, api, method }))
}

fn log(ctx: &dyn Calls, message: &str) -> Result<(), Error> {
    let log = cell::resolve(ctx, ROOT, "/sys/log")?;
    ops::put(ctx, log, message.as_bytes().to_vec()).map(|_| ())
}
