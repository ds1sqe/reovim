//! Owner-independent command ABI adapter.
//!
//! Method 1, `value`, takes `Request { surface: String, args: Input }`.
//! Input fields follow the Fipe declaration's argument order; a host
//! value uses an empty record. Method 0 remains the old shell's `run`.
//! Method 2, `show`, takes the same envelope with the semantic value as
//! `args`; host-answered Show members use it. Wire record names are
//! qualified under the command owner. An Ok/Err choice becomes Result:
//! owner error words are tier 1, whereas a host Error becomes the
//! executor's `namespace.name: Error` Fault at tier 2.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use fipe::ir::Tables;
use fipe::value::Value;
use reovim_kernel_interface::{Error, Field, Method, Rd, Ty};
use reovim_sdk::dynamic::{self, Value as Wire};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::value::{CallError, Mapping, Resources};

pub fn output(
    report: &fipe::session::Report,
    tables: &Tables,
    node: usize,
    surface: &str,
    value: &Value,
    resources: &mut Resources<'_>,
) -> Result<Option<Vec<u8>>, CallError> {
    if byte_line(report, tables.nodes[node].span) {
        let Value::Seq(values) = value else {
            return Err(Error::Invalid.into());
        };
        let bytes = values.iter().map(|value| {
            u8::try_from(crate::value::unsigned(value)?)
                .map_err(|_| Error::Invalid)
        });
        return Ok(Some(bytes.collect::<Result<_, _>>()?));
    }
    display(tables, surface, value, resources)
        .map(|text| text.map(String::into_bytes))
}

fn byte_line(report: &fipe::session::Report, span: fipe::token::Span) -> bool {
    let (Some(module), Some(typed)) = (&report.module, &report.typed) else {
        return false;
    };
    module.entries.iter().any(|entry| {
        let fipe::ast::Entry::Line(id) = entry else { return false };
        module.expr(*id).is_some_and(|expr| expr.span == span)
            && typed.expr(*id).is_some_and(byte_type)
    })
}

fn byte_type(ty: &fipe::types::Type) -> bool {
    use fipe::resolve::Origin;
    use fipe::types::Type;
    let Type::Named { name, arguments } = ty else { return false };
    if name.origin != Origin::Prelude || name.name != "Vec" {
        return false;
    }
    let [Type::Limited { name, .. }] = arguments.as_slice() else {
        return false;
    };
    matches!(name.as_ref(), Type::Named { name, .. }
        if name.origin == Origin::Prelude && name.name == "U8")
}

fn display(
    tables: &Tables,
    surface: &str,
    value: &Value,
    resources: &mut Resources<'_>,
) -> Result<Option<String>, CallError> {
    if let Value::Text(text) = value {
        let mut text = text.as_ref().clone();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        return Ok(Some(text));
    }
    let Value::Record(record) = value else { return Ok(None) };
    let meaning = &tables.meanings[record.meaning];
    let owner = &tables.namespaces[meaning.namespace];
    if !tables.declarations.iter().any(|declared| {
        declared.namespace == meaning.namespace && declared.label == "show"
    }) {
        return Ok(None);
    }
    let args = core::slice::from_ref(value);
    match showing(tables, surface, owner, args, resources) {
        Ok(_) => {}
        Err(Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let Value::Text(text) =
        call(tables, surface, owner, "show", args, resources)?
    else {
        return Err(Error::Invalid.into());
    };
    Ok(Some(text.as_ref().clone()))
}

pub fn call(
    tables: &Tables,
    surface: &str,
    owner: &str,
    name: &str,
    args: &[Value],
    resources: &mut Resources<'_>,
) -> Result<Value, CallError> {
    let (rd, api, method) = if name == "show" {
        showing(tables, surface, owner, args, resources)?
    } else {
        let rd = named(resources.ctx, surface, name)?;
        let (api, method) = ops::method(resources.ctx, rd, "value")?;
        if method.number != 1 {
            return Err(Error::Unsupported.into());
        }
        (rd, api, method)
    };
    let input = qualified(&method.input, owner);
    let Ty::Record(_, fields) = &input else {
        return Err(Error::Invalid.into());
    };
    let [surface_field, arguments] = fields.as_slice() else {
        return Err(Error::Invalid.into());
    };
    if surface_field.name != "surface" || arguments.name != "args" {
        return Err(Error::Invalid.into());
    }
    let mut mapping = Mapping { tables, home: "", resources };
    let arguments = if method.number == 2 {
        let [value] = args else { return Err(Error::Invalid.into()) };
        mapping.to_wire(&arguments.ty, value)?
    } else {
        arguments_wire(&mapping, &arguments.ty, args)?
    };
    let home = cell::resolve(mapping.resources.ctx, ROOT, surface)?;
    let home = ops::where_is(mapping.resources.ctx, home)?;
    let input = Wire::Record(alloc::vec![
        ("surface".into(), Wire::Utf8(home)),
        ("args".into(), arguments),
    ]);
    let bytes = ops::call(
        mapping.resources.ctx,
        rd,
        api,
        &method,
        dynamic::encode(&method.input, &input)?,
    )?;
    let mut output = qualified(&method.output, owner);
    if returns_result(tables, owner, name)
        && let Ty::Choice(label, _) = &mut output
    {
        *label = "prelude.Result".into();
    }
    let value = dynamic::decode(&output, &bytes)?;
    mapping.lift(&output, value).map_err(Into::into)
}

fn returns_result(tables: &Tables, owner: &str, name: &str) -> bool {
    let result = fipe::value::Prelude::new(tables).result;
    tables.declarations.iter().any(|declared| {
        if tables.namespaces[declared.namespace] != owner
            || declared.label != name
        {
            return false;
        }
        let mut ty = &declared.ty;
        while let fipe::ir::Type::Function { result, .. } = ty {
            ty = result;
        }
        matches!(ty, fipe::ir::Type::Meaning { index, .. }
            if Some(*index) == result)
    })
}

fn arguments_wire(
    mapping: &Mapping<'_, '_>,
    ty: &Ty,
    args: &[Value],
) -> Result<Wire, Error> {
    let Ty::Record(_, fields) = ty else { return Err(Error::Invalid) };
    if fields.len() != args.len() {
        return Err(Error::Invalid);
    }
    let fields = fields
        .iter()
        .zip(args)
        .map(|(field, value)| {
            Ok((field.name.clone(), mapping.to_wire(&field.ty, value)?))
        })
        .collect::<Result<_, Error>>()?;
    Ok(Wire::Record(fields))
}

fn named(
    ctx: &dyn reovim_kernel_interface::Calls,
    surface: &str,
    name: &str,
) -> Result<Rd, Error> {
    for bin in bins(surface) {
        match cell::resolve(ctx, ROOT, &format!("{bin}/{name}")) {
            Ok(rd) => return Ok(rd),
            Err(Error::Invalid | Error::Unsupported) => {}
            Err(error) => return Err(error),
        }
    }
    Err(Error::Unsupported)
}

fn bins(surface: &str) -> [String; 3] {
    [format!("{surface}/bin"), "/self/bin".into(), "/bin".into()]
}

fn showing(
    tables: &Tables,
    surface: &str,
    owner: &str,
    args: &[Value],
    resources: &Resources<'_>,
) -> Result<(Rd, reovim_kernel_interface::Hash, Method), Error> {
    let [Value::Record(record)] = args else {
        return Err(Error::Invalid);
    };
    let meaning = &tables.meanings[record.meaning];
    if tables.namespaces[meaning.namespace] != owner {
        return Err(Error::Invalid);
    }
    for path in bins(surface) {
        let Ok(bin) = cell::resolve(resources.ctx, ROOT, &path) else {
            continue;
        };
        if let Some(method) = show_in(resources, bin, &meaning.label)? {
            return Ok(method);
        }
    }
    Err(Error::Unsupported)
}

fn show_in(
    resources: &Resources<'_>,
    bin: Rd,
    label: &str,
) -> Result<Option<(Rd, reovim_kernel_interface::Hash, Method)>, Error> {
    for rd in ops::children(resources.ctx, bin)? {
        if let Some(method) = show_method(resources, rd, label)? {
            return Ok(Some(method));
        }
    }
    Ok(None)
}

fn show_method(
    resources: &Resources<'_>,
    rd: Rd,
    label: &str,
) -> Result<Option<(Rd, reovim_kernel_interface::Hash, Method)>, Error> {
    let (api, method) = match ops::method(resources.ctx, rd, "show") {
        Ok(method) => method,
        Err(Error::Unsupported | Error::Invalid) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Ty::Record(_, fields) = &method.input else { return Ok(None) };
    let Some(field) = fields.iter().find(|field| field.name == "args") else {
        return Ok(None);
    };
    let Ty::Record(name, _) = &field.ty else { return Ok(None) };
    Ok((method.number == 2 && name.rsplit('.').next() == Some(label))
        .then_some((rd, api, method)))
}

fn qualified(ty: &Ty, owner: &str) -> Ty {
    let fields = |fields: &[Field]| {
        fields
            .iter()
            .map(|field| Field {
                name: field.name.clone(),
                ty: qualified(&field.ty, owner),
            })
            .collect()
    };
    let name = |name: &str| {
        format!("{owner}.{}", name.rsplit('.').next().unwrap_or(name))
    };
    match ty {
        Ty::Record(label, parts) => Ty::Record(name(label), fields(parts)),
        Ty::Choice(label, parts) => Ty::Choice(name(label), fields(parts)),
        Ty::Sequence(max, item) => {
            Ty::Sequence(*max, alloc::boxed::Box::new(qualified(item, owner)))
        }
        Ty::Array(max, item) => {
            Ty::Array(*max, alloc::boxed::Box::new(qualified(item, owner)))
        }
        ty => ty.clone(),
    }
}

#[cfg(test)]
mod tests;
