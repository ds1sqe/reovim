//! Owner-independent command ABI adapter.
//!
//! Method 1, `value`, takes `Request { surface: String, args: Input }`.
//! Input fields follow the Fipe declaration's argument order; a host
//! value uses an empty record.
//! Method 2, `show`, takes the same envelope with the semantic value as
//! `args` and an explicit `presentation: Bool`. Evaluation casts use false
//! for plain data; final-value presentation uses true for surface styling.
//! Wire record names are
//! qualified under the command owner. An Ok/Err choice becomes Result:
//! owner error words are tier 1, whereas a host Error becomes the
//! executor's `namespace.name: Error` Fault at tier 2.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use fipe::ast::{Entry, ItemKind, TypeKind};
use fipe::decl::{Declarations, Namespace};
use fipe::ir::Tables;
use fipe::value::Value;
use reovim_kernel_interface::{Error, Field, Method, Rd, Ty};
use reovim_sdk::dynamic::{self, Value as Wire};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::value::{CallError, Mapping, Resources};

pub fn output(
    declarations: &Declarations,
    report: &fipe::session::Report,
    tables: &Tables,
    node: usize,
    surface: &str,
    value: &Value,
    resources: &mut Resources<'_>,
) -> Result<Option<Vec<u8>>, CallError> {
    let mut ty = line_type(report, tables.nodes[node].span);
    let value = match value {
        Value::Record(record)
            if Some(record.meaning)
                == fipe::value::Prelude::new(tables).result =>
        {
            ty = ty.and_then(|ty| result_payload(ty, record.constructor));
            record.fields.first().ok_or(Error::Invalid)?
        }
        value => value,
    };
    if value == &Value::Unit {
        return Ok(Some(Vec::new()));
    }
    if ty.is_some_and(byte_type) {
        let Value::Seq(values) = value else {
            return Err(Error::Invalid.into());
        };
        let bytes = values.iter().map(|value| {
            u8::try_from(crate::value::unsigned(value)?)
                .map_err(|_| Error::Invalid)
        });
        return Ok(Some(bytes.collect::<Result<_, _>>()?));
    }
    if let Some(element) = ty.and_then(host_vector) {
        let Value::Seq(values) = value else {
            return Err(Error::Invalid.into());
        };
        return display_vector(
            declarations,
            tables,
            surface,
            element,
            values,
            resources,
        );
    }
    let host = matches!(ty, Some(fipe::types::Type::Named { name, .. })
        if matches!(name.origin, fipe::resolve::Origin::Host(_)));
    display(declarations, tables, surface, value, resources, host)
        .map(|text| text.map(String::into_bytes))
}

fn host_vector(ty: &fipe::types::Type) -> Option<&fipe::types::TypeName> {
    use fipe::resolve::Origin;
    use fipe::types::Type;
    let element = match ty {
        Type::Named { name, arguments }
            if name.origin == Origin::Prelude && name.name == "Vec" =>
        {
            arguments.first()?
        }
        // What a written list is.
        Type::Array { element, .. } => element,
        _ => return None,
    };
    let Type::Named { name, .. } = element else { return None };
    matches!(name.origin, Origin::Host(_)).then_some(name)
}

fn display_vector(
    declarations: &Declarations,
    tables: &Tables,
    surface: &str,
    element: &fipe::types::TypeName,
    values: &[Value],
    resources: &mut Resources<'_>,
) -> Result<Option<Vec<u8>>, CallError> {
    let fipe::resolve::Origin::Host(owner) = &element.origin else {
        return Err(Error::Invalid.into());
    };
    match find_show(declarations, resources, surface, owner, &element.name) {
        Ok(_) => {}
        Err(Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut output = Vec::new();
    for value in values {
        let Some(text) =
            display(declarations, tables, surface, value, resources, true)?
        else {
            return Ok(None);
        };
        output.extend(text.as_bytes());
    }
    Ok(Some(output))
}

fn line_type(
    report: &fipe::session::Report,
    span: fipe::token::Span,
) -> Option<&fipe::types::Type> {
    let (Some(module), Some(typed)) = (&report.module, &report.typed) else {
        return None;
    };
    module.entries.iter().find_map(|entry| {
        let fipe::ast::Entry::Line(id) = entry else { return None };
        module.expr(*id).filter(|expr| expr.span == span)?;
        typed.expr(*id)
    })
}

fn result_payload(
    ty: &fipe::types::Type,
    index: usize,
) -> Option<&fipe::types::Type> {
    let fipe::types::Type::Named { arguments, .. } = ty else { return None };
    arguments.get(index)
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
    declarations: &Declarations,
    tables: &Tables,
    surface: &str,
    value: &Value,
    resources: &mut Resources<'_>,
    host: bool,
) -> Result<Option<String>, CallError> {
    if let Value::Text(text) = value {
        let mut text = text.as_ref().clone();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        return Ok(Some(text));
    }
    let Value::Record(record) = value else { return Ok(None) };
    let meaning = &tables.meanings[record.meaning];
    let owner = &tables.namespaces[meaning.namespace];
    if !host {
        return Ok(None);
    }
    let args = core::slice::from_ref(value);
    match showing(declarations, tables, surface, owner, args, resources) {
        Ok(_) => {}
        Err(Error::Unsupported) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let Value::Text(text) =
        call(declarations, tables, surface, owner, None, args, resources)?
    else {
        return Err(Error::Invalid.into());
    };
    Ok(Some(text.as_ref().clone()))
}

pub fn call(
    declarations: &Declarations,
    tables: &Tables,
    surface: &str,
    owner: &str,
    name: Option<&str>,
    args: &[Value],
    resources: &mut Resources<'_>,
) -> Result<Value, CallError> {
    let presentation = name.is_none();
    let name = name.unwrap_or("show");
    let (rd, api, method) = if name == "show" {
        showing(declarations, tables, surface, owner, args, resources)?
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
    let surface_field = fields.first().ok_or(Error::Invalid)?;
    let arguments = fields
        .iter()
        .find(|field| field.name == "args")
        .ok_or(Error::Invalid)?;
    if surface_field.name != "surface" {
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
    let mut fields = alloc::vec![("surface".into(), Wire::Utf8(home))];
    if method.number == 2 {
        fields.push(("presentation".into(), Wire::Bool(presentation)));
    }
    fields.push(("args".into(), arguments));
    let input = Wire::Record(fields);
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
    if returns_stream(tables, owner, name) {
        let Wire::Rd(rd) = value else { return Err(Error::Invalid.into()) };
        return mapping.resources.stream(rd).map_err(Into::into);
    }
    mapping.lift(&output, value).map_err(Into::into)
}

fn returns_stream(tables: &Tables, owner: &str, name: &str) -> bool {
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
        let fipe::ir::Type::Meaning { index, arguments } = ty else {
            return false;
        };
        let meaning = &tables.meanings[*index];
        meaning.label == "Rd"
            && tables.namespaces[meaning.namespace] == "commands"
            && matches!(arguments.as_slice(),
                [fipe::ir::Type::Meaning { index, .. }]
                if tables.meanings[*index].label == "Stream"
                    && tables.namespaces[tables.meanings[*index].namespace]
                        == "commands")
    })
}

/// Whether a line is `cat -raw`, alone, in parentheses or braces, or at the
/// end of a pipe: its bytes are the file's, so nothing is taken out of them.
pub fn raw_line(
    report: &fipe::session::Report,
    tables: &Tables,
    node: usize,
) -> bool {
    use fipe::ast::{ArgumentKind, ExprKind};
    let Some(module) = &report.module else { return false };
    let mut line = module.entries.iter().find_map(|entry| {
        let fipe::ast::Entry::Line(id) = entry else { return None };
        let line = module.expr(*id)?;
        (line.span == tables.nodes[node].span).then_some(line)
    });
    // What is printed is the end of a pipe, and the last line in
    // parentheses or braces.
    loop {
        line = match line.map(|line| &line.kind) {
            Some(ExprKind::Pipe { right, .. }) => module.expr(*right),
            Some(ExprKind::Group(lines) | ExprKind::Block(lines)) => {
                lines.last().and_then(|line| module.expr(*line))
            }
            _ => break,
        };
    }
    let Some(ExprKind::Call { callee, arguments, .. }) =
        line.map(|line| &line.kind)
    else {
        return false;
    };
    let named = module.expr(*callee).is_some_and(|callee| {
        matches!(&callee.kind, ExprKind::Name(name)
            if name.segments.last().is_some_and(|name| name == "cat"))
    });
    named
        && arguments.iter().any(|argument| {
            matches!(&argument.kind, ArgumentKind::Flag { name, value: None }
                if name == "raw")
        })
}

pub fn stream_line(
    report: &fipe::session::Report,
    tables: &Tables,
    node: usize,
) -> bool {
    use fipe::resolve::Origin;
    use fipe::types::Type;
    let Some(Type::Named { name, arguments }) =
        line_type(report, tables.nodes[node].span)
    else {
        return false;
    };
    name.origin == Origin::Commands
        && name.name == "Rd"
        && matches!(arguments.as_slice(), [Type::Named { name, .. }]
            if name.origin == Origin::Commands && name.name == "Stream")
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
    declarations: &Declarations,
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
    find_show(declarations, resources, surface, owner, &meaning.label)
}

fn find_show(
    declarations: &Declarations,
    resources: &Resources<'_>,
    surface: &str,
    owner: &str,
    label: &str,
) -> Result<(Rd, reovim_kernel_interface::Hash, Method), Error> {
    let namespace = declarations.get_module(owner).ok_or(Error::Unsupported)?;
    if !declares_show(namespace, label) {
        return Err(Error::Unsupported);
    }
    for path in bins(surface) {
        let Ok(bin) = cell::resolve(resources.ctx, ROOT, &path) else {
            continue;
        };
        if let Some(method) = show_in(resources, bin, label, namespace)? {
            return Ok(method);
        }
    }
    Err(Error::Unsupported)
}

/// Whether the owner itself declares `impl label: Show`. A command's wire
/// record does not name the owner, so another owner's record of the same
/// label would otherwise pass for it.
fn declares_show(namespace: &Namespace, label: &str) -> bool {
    let module = &namespace.module;
    let is = |ty, wanted: &str| {
        module.ty(ty).is_some_and(|ty| {
            matches!(&ty.kind, TypeKind::Named { name, .. }
                if name.segments == [wanted])
        })
    };
    module.entries.iter().any(|entry| {
        let Entry::Item(item) = entry else { return false };
        matches!(item.kind, ItemKind::Impl { target, claim: Some(claim), .. }
            if is(target, label) && is(claim, "Show"))
    })
}

fn show_in(
    resources: &Resources<'_>,
    bin: Rd,
    label: &str,
    namespace: &Namespace,
) -> Result<Option<(Rd, reovim_kernel_interface::Hash, Method)>, Error> {
    for rd in ops::children(resources.ctx, bin)? {
        if let Some(method) = show_method(resources, rd, label, namespace)? {
            return Ok(Some(method));
        }
    }
    Ok(None)
}

fn show_method(
    resources: &Resources<'_>,
    rd: Rd,
    label: &str,
    namespace: &Namespace,
) -> Result<Option<(Rd, reovim_kernel_interface::Hash, Method)>, Error> {
    let info = ops::info(resources.ctx, rd)?;
    let Some(name) = info.name else { return Ok(None) };
    if namespace.value(&name).is_none() {
        return Ok(None);
    }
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
