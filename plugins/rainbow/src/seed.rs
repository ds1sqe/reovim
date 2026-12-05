//! Only delimiter-owning ancestry contributes to the initial stack.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle};
use reovim_sdk::ops;
use reovim_syntax_api::view::Nodes;

use crate::stack::{self, Opening};

/// Replay grammar captures where the opening delimiter follows other syntax.
pub fn start(at: u64, nodes: &Nodes) -> Result<u64, Error> {
    let mut from = at;
    for node in nodes.items.iter().filter(|n| n.at < at) {
        let kind = node.kind.as_str();
        if matches!(kind, "ERROR" | "tuple_struct_pattern" | "struct_pattern") {
            // shortcut: omit ambiguous prefix seeds until spans are exposed.
            return Err(Error::Unsupported);
        }
        if !node.missing
            && node.len != 0
            && matches!(
                kind,
                "index_expression"
                    | "macro_definition"
                    | "token_repetition"
                    | "visibility_modifier"
            )
        {
            from = from.min(node.at);
        }
    }
    Ok(from)
}

pub fn read(
    ctx: &dyn Calls,
    draft: Handle,
    at: u64,
    nodes: &Nodes,
) -> Result<Vec<Opening>, Error> {
    let mut result: Vec<Opening> = Vec::new();
    for node in nodes.items.iter().rev().filter(|n| n.at < at) {
        let tree = node.kind == "token_tree";
        if owner(&node.kind).is_none() && !tree {
            continue;
        }
        if node.len == 0 || node.missing {
            continue;
        }
        let offset = match node.kind.as_str() {
            "attribute_item" => 1,
            "inner_attribute_item" => 2,
            _ => 0,
        };
        let position = node.at.checked_add(offset).ok_or(Error::Invalid)?;
        let byte = ops::read(ctx, draft, position, 1)?;
        let Some(&byte) = byte.first() else { return Err(Error::Stale) };
        let open = if tree {
            stack::closing(byte).map(|_| byte)
        } else {
            owner(&node.kind)
        };
        let Some(open) = open else { continue };
        if position >= at {
            continue;
        }
        if byte != open {
            return Err(Error::Unsupported);
        }
        if result.last().is_some_and(|v| v.at == position) {
            continue;
        }
        if result.len() == stack::DEPTH {
            return Err(Error::NoSpace);
        }
        let close = stack::closing(open).ok_or(Error::Invalid)?;
        result.push(Opening { at: position, close });
    }
    Ok(result)
}

fn owner(kind: &str) -> Option<u8> {
    Some(match kind {
        "arguments"
        | "parameters"
        | "unit_type"
        | "unit_expression"
        | "tuple_expression"
        | "tuple_type"
        | "tuple_pattern"
        | "parenthesized_expression"
        | "ordered_field_declaration_list"
        | "argument_list"
        | "parameter_list"
        | "formal_parameters"
        | "tuple" => b'(',
        "array"
        | "array_expression"
        | "array_type"
        | "slice_pattern"
        | "list"
        | "list_pattern"
        | "attribute_item"
        | "inner_attribute_item" => b'[',
        "object"
        | "block"
        | "declaration_list"
        | "field_declaration_list"
        | "field_initializer_list"
        | "enum_variant_list"
        | "match_block"
        | "use_list"
        | "compound_statement"
        | "statement_block"
        | "dictionary"
        | "set"
        | "table_constructor" => b'{',
        "type_arguments" | "type_parameters" | "bracketed_type"
        | "for_lifetimes" => b'<',
        _ => return None,
    })
}
