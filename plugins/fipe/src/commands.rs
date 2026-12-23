//! CLI declarations, metadata, and their host-call adapter.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use fipe::ast::{Entry, ItemKind, TypeKind};
use fipe::decl::{Declarations, Kind, Namespace};
use fipe::value::Value;
use reovim_client_api::exec::Command;
use reovim_fs_api::climb::{climbed, parent_in_tree};
use reovim_kernel_interface::{Calls, Error, Flags};
use reovim_sdk::env::{self, Level};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::value::CallError;

const OWNERS: &[(&str, &str, &str, &str)] = &[
    ("sdk", "", "", include_str!("../../../sdk/rust/commands.fipe")),
    ("vim", "", "/self/vim", include_str!("../../vim/commands.fipe")),
    ("client", "", "", include_str!("../../../clients/core/commands.fipe")),
    ("notebook", "", "/self/vim", include_str!("../../notebook/commands.fipe")),
    (
        "diagnostics",
        "",
        "/self/vim",
        include_str!("../../diagnostics/commands.fipe"),
    ),
    ("git", "", "/self/vim", include_str!("../../git/commands.fipe")),
    ("cli", "", "", include_str!("../../cli/commands.fipe")),
    ("cli.env", "env.", "", include_str!("../../cli/env.fipe")),
    (
        "coreutils",
        "",
        "",
        include_str!("../../../modules/coreutils/commands.fipe"),
    ),
    (
        "sysutils",
        "",
        "",
        include_str!("../../../modules/sysutils/commands.fipe"),
    ),
];

pub fn owns_module(name: &str) -> bool {
    OWNERS.iter().any(|(owner, _, _, _)| *owner == name)
}

pub fn declarations(declarations: &mut Declarations) -> Result<(), Error> {
    declarations
        .commands(include_str!("../../../sdk/rust/resources.fipe"))
        .map_err(|_| Error::Invalid)?;
    for (owner, _, _, text) in OWNERS {
        declarations.module(owner, text).map_err(|_| Error::Invalid)?;
    }
    Ok(())
}

pub fn metadata(declarations: &Declarations, surface: &str) -> Vec<Command> {
    OWNERS
        .iter()
        .filter(|(_, _, home, _)| home.is_empty() || *home == surface)
        .filter_map(|(owner, prefix, _, _)| {
            declarations
                .get_module(owner)
                .map(|namespace| names(namespace, prefix))
        })
        .flatten()
        .collect()
}

pub fn imports(declarations: &Declarations, surface: &str) -> String {
    let mut imports = String::from("use cli.env\n");
    for (owner, prefix, home, _) in OWNERS {
        if !prefix.is_empty() || !home.is_empty() && *home != surface {
            continue;
        }
        let Some(namespace) = declarations.get_module(owner) else { continue };
        for value in &namespace.values {
            let _ = writeln!(imports, "use {owner}.{}", value.name);
        }
    }
    imports
}

pub fn session(
    declarations: Declarations,
    surface: &str,
) -> Result<fipe::session::Session, Error> {
    let imports = imports(&declarations, surface);
    let mut session = fipe::session::Session::new(declarations);
    let fipe::embed::Outcome::Done(report) = session.line(&imports) else {
        return Err(Error::Invalid);
    };
    if !report.diagnostics.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(session)
}

fn names(namespace: &Namespace, prefix: &str) -> Vec<Command> {
    namespace
        .values
        .iter()
        .filter_map(|declared| command(namespace, prefix, declared))
        .collect()
}

fn command(
    namespace: &Namespace,
    prefix: &str,
    declared: &fipe::decl::Declared,
) -> Option<Command> {
    let name = format!("{prefix}{}", declared.name);
    let spots = match &declared.kind {
        Kind::Function { spots, .. } => spots.as_slice(),
        Kind::Value { .. } => &[],
        _ => return None,
    };
    let mut form = name.clone();
    let mut flags = Vec::new();
    for spot in spots {
        let Some(label) = &spot.name else { continue };
        flags.push(format!("-{label}"));
        let boolean = namespace.module.ty(spot.ty).is_some_and(|ty| {
            matches!(&ty.kind, TypeKind::Named { name, .. }
                if name.segments.as_slice() == ["Bool"])
        });
        let part = if boolean {
            format!("[-{label}]")
        } else if spot.default.is_some() {
            format!("[{label}]")
        } else {
            format!("<{label}>")
        };
        let _ = write!(form, " {part}");
    }
    let doc = documentation(namespace, &declared.name).unwrap_or_default();
    Some(Command { name, doc, form, flags })
}

fn documentation(namespace: &Namespace, label: &str) -> Option<String> {
    namespace.module.entries.iter().find_map(|entry| {
        let Entry::Item(item) = entry else { return None };
        let ItemKind::Declare { name, .. } = &item.kind else { return None };
        (name.segments.last().is_some_and(|name| name == label))
            .then(|| item.doc.clone().unwrap_or_default())
    })
}

pub fn help(commands: &[Command], name: &str) -> Result<String, CallError> {
    if !name.is_empty() {
        return commands
            .iter()
            .find(|command| command.name == name)
            .map(help_line)
            .ok_or_else(|| CallError::Said(unknown(name)));
    }
    let mut commands: Vec<_> = commands.iter().collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(commands.into_iter().map(help_line).collect())
}

/// `help tree` without quotes hands over what `tree` prints, so only the
/// start of a name is said again.
fn unknown(name: &str) -> String {
    let start: String =
        name.lines().next().unwrap_or("").chars().take(40).collect();
    format!("no command is named {start:?}; a name is quoted: help \"tree\"")
}

fn help_line(command: &Command) -> String {
    let pad = 32_usize.saturating_sub(command.form.chars().count()).max(2);
    if command.doc.is_empty() {
        return format!("{}\n", command.form);
    }
    format!("{}{}{}\n", command.form, " ".repeat(pad), command.doc)
}

pub fn call(
    ctx: &dyn Calls,
    surface: &str,
    namespace: &str,
    name: &str,
    args: &[Value],
    commands: &[Command],
) -> Result<Value, CallError> {
    let home = cell::resolve(ctx, ROOT, surface)?;
    let text = match (namespace, name, args) {
        ("cli", "cd", [Value::Text(target)]) => {
            cd(ctx, home, target)?;
            return Ok(Value::Unit);
        }
        ("cli", "source", [Value::Text(path)]) => {
            let cwd = env::get(ctx, home, "cwd")?.unwrap_or_else(|| "/".into());
            let cwd = cell::resolve(ctx, ROOT, &cwd)?;
            let (cwd, path) = climbed(ctx, cwd, path, parent_in_tree)?;
            let path = cell::resolve(ctx, cwd, path)?;
            let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
            let out = ops::call(
                ctx,
                service,
                reovim_client_api::exec::hash(),
                &reovim_client_api::exec::decl().methods[1],
                reovim_sdk::encode(&reovim_client_api::exec::File {
                    surface: surface.into(),
                    path: ops::where_is(ctx, path)?,
                }),
            )?;
            let out = reovim_sdk::decode(&out)?;
            ops::bytes(ctx, out)?;
            return Ok(Value::Unit);
        }
        ("cli", "pwd", []) => {
            env::get(ctx, home, "cwd")?.unwrap_or_else(|| "/".into())
        }
        ("cli", "help", [Value::Text(name)]) => help(commands, name)?,
        ("cli.env", "where", [Value::Text(key)]) => env::trace(ctx, home, key)?,
        ("cli.env", "log", [from]) => log(ctx, crate::value::unsigned(from)?)?,
        _ => return Err(Error::Unsupported.into()),
    };
    Ok(Value::Text(Rc::new(text)))
}

fn cd(
    ctx: &dyn Calls,
    home: reovim_kernel_interface::Rd,
    target: &str,
) -> Result<(), Error> {
    let cwd = env::get(ctx, home, "cwd")?.unwrap_or_else(|| "/".into());
    let target = if target == "-" {
        env::get(ctx, home, "cwd.previous")?.ok_or(Error::Invalid)?
    } else {
        target.into()
    };
    let from = cell::resolve(ctx, ROOT, &cwd)?;
    // The directory a shell finds; the tree gives a link its own parent.
    let (from, target) = climbed(ctx, from, &target, parent_in_tree)?;
    let rd = cell::resolve(ctx, from, target)?;
    if !ops::info(ctx, rd)?.flags.contains(Flags::CONTAINER) {
        return Err(Error::Unsupported);
    }
    let path = ops::where_is(ctx, rd)?;
    env::set(ctx, home, Level::Surface, "cwd.previous", &cwd)?;
    env::set(ctx, home, Level::Surface, "cwd", &path)
}

fn log(ctx: &dyn Calls, from: u64) -> Result<String, Error> {
    use reovim_kernel_interface::Rights;
    let rd = cell::resolve(ctx, ROOT, "/sys/log")?;
    let h = ctx.open(rd, Rights::READ)?;
    let result = env_lines(ctx, h, from);
    let closed = ops::close(ctx, h);
    let text = result?;
    closed?;
    Ok(text)
}

fn env_lines(
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    mut next: u64,
) -> Result<String, Error> {
    use reovim_kernel_interface::{Op, Out};
    let mut text = String::new();
    loop {
        let reply = ctx.submit(Op::Read { h, at: next, len: 64 * 1024 });
        let Out::Bytes(bytes) = ops::ready(reply)? else {
            return Err(Error::Invalid);
        };
        let entries = reovim_sdk::log::parse(&bytes);
        let Some(last) = entries.last() else { return Ok(text) };
        next = last.seq.checked_add(1).ok_or(Error::NoSpace)?;
        text.extend(
            entries
                .iter()
                .filter(|entry| entry.bytes.starts_with(b"env: "))
                .map(reovim_sdk::log::Entry::line),
        );
    }
}

#[cfg(test)]
mod tests;
