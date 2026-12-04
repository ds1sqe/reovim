//! The searchable text and the command to run are separate picker values.

use super::{Choice, Source, push};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{chrome::keymap::Binding, exec::Command};
use reovim_kernel_interface::Error;
use reovim_plugin_vim::{Vim, bins::canonical, ex_parts};

pub(super) fn source(commands: &[Command], vim: &Vim) -> Result<Source, Error> {
    let mut bound: BTreeMap<_, Vec<&Binding>> =
        commands.iter().map(|c| (c.name.as_str(), Vec::new())).collect();
    for binding in vim.key_bindings() {
        let token = binding.line.split_whitespace().next().unwrap_or("");
        let name = if bound.contains_key(token) {
            token
        } else {
            canonical(ex_parts(&binding.line).1)
        };
        if let Some(keys) = bound.get_mut(name) {
            keys.push(binding);
        }
    }

    let mut rows = ("Commands> ", Vec::new(), BTreeMap::new());
    let mut bytes = 4;
    for command in commands {
        let keys = &bound[command.name.as_str()];
        for key in keys {
            add(&mut rows, &mut bytes, command, Some(key))?;
        }
        if !keys.iter().any(|key| canonical(&key.line) == command.name) {
            add(&mut rows, &mut bytes, command, None)?;
        }
    }
    Ok(rows)
}

fn add(
    rows: &mut Source,
    bytes: &mut usize,
    command: &Command,
    binding: Option<&Binding>,
) -> Result<(), Error> {
    let line = binding.map_or(&command.name, |b| &b.line);
    // Leave room for the key and help when a user's command spans a page.
    let mut label = if line.len() > 512 {
        format!(":{}...", &line[..line.floor_char_boundary(509)])
    } else {
        format!(":{line}")
    };
    if let Some(binding) = binding {
        label.push_str("  ");
        label.push_str(&binding.keys);
        if !binding.doc.is_empty() && !command.doc.starts_with(&binding.doc) {
            label.push_str("  ");
            label.push_str(&binding.doc);
        }
    }
    if !command.doc.is_empty() {
        label.push_str("  ");
        label.push_str(&command.doc);
    }
    if !line.contains(&command.name) {
        label.push_str("  :");
        label.push_str(&command.name);
    }
    if label.len() > 1024 {
        label.truncate(label.floor_char_boundary(1021));
        label.push_str("...");
    }
    let id = rows.1.len() as u64;
    push(&mut rows.1, bytes, id, label, String::new())?;
    rows.2.insert(
        id,
        Choice::Command { name: command.name.clone(), line: line.clone() },
    );
    Ok(())
}
