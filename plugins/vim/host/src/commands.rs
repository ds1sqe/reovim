//! Typed command calls reuse the effects behind the retained bin route.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd, Ty};
use reovim_plugin_vim::bins::{canonical, declared};
use reovim_sdk::dynamic::{self, Value};
use reovim_sdk::{cell, decode, env, ops, walk::ROOT};

use crate::{E481, E492, Editor, bins, named};

pub fn dispatch(
    editor: &Editor,
    ctx: &dyn Calls,
    rd: Rd,
    input: &[u8],
) -> Result<Vec<u8>, Error> {
    editor.vim.borrow_mut().rung();
    let name = named(ctx, rd)?;
    let (_, declaration) = declared()
        .into_iter()
        .find(|(full, _)| *full == canonical(&name))
        .ok_or(Error::Unsupported)?;
    let legacy = &declaration.methods[0];
    let method = &declaration.methods[1];
    let request = dynamic::decode(&method.input, input)?;
    let Some(Value::Utf8(surface)) = request.field("surface") else {
        return Err(Error::Invalid);
    };
    let home = cell::resolve(ctx, ROOT, surface)?;
    let range = env::get(ctx, home, "range")?.unwrap_or_default();
    let bang = match env::get(ctx, home, "bang")?.as_deref() {
        None | Some("" | "false" | "False") => false,
        Some("true" | "True") => true,
        _ => return Err(Error::Invalid),
    };
    let Ty::Record(_, fields) = &legacy.input else {
        return Err(Error::Invalid);
    };
    if !range.is_empty() && !fields.iter().any(|f| f.name == "address") {
        editor.fails(E481);
        return answer(&method.output, Err(E481.into()));
    }
    if bang && !fields.iter().any(|f| f.name == "bang") {
        editor.fails("E477: No ! allowed");
        return answer(&method.output, Err("E477: No ! allowed".into()));
    }
    let args = request.field("args").ok_or(Error::Invalid)?;
    let values = fields
        .iter()
        .map(|field| {
            let value = match field.name.as_str() {
                "address" => Value::Utf8(range.clone()),
                "bang" => Value::Bool(bang),
                name => args.field(name).cloned().ok_or(Error::Invalid)?,
            };
            Ok((field.name.clone(), value))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let input = dynamic::encode(&legacy.input, &Value::Record(values))?;
    let output = bins::dispatch(editor, ctx, rd, 0, &input)?;
    let output = decode(&output)?;
    let text = String::from_utf8(ops::bytes(ctx, output)?)
        .map_err(|_| Error::Invalid)?;
    let failed = editor.vim.borrow_mut().rung();
    if failed {
        editor.fails(&text);
    } else {
        editor.says(&text);
    }
    answer(&method.output, if failed { Err(text) } else { Ok(text) })
}

fn answer(ty: &Ty, result: Result<String, String>) -> Result<Vec<u8>, Error> {
    let Ty::Choice(_, variants) = ty else { return Err(Error::Invalid) };
    let (name, value) = match result {
        Ok(_) if variants[0].ty == Ty::Unit => ("Ok", Value::Unit),
        Ok(text) => ("Ok", Value::Utf8(text)),
        Err(text) => ("Err", Value::Utf8(text)),
    };
    dynamic::encode(ty, &Value::Choice(name.into(), Box::new(value)))
}
