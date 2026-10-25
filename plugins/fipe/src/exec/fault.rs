//! Normalize only Fault coordinates that belong to this submitted source.

use alloc::{string::ToString, vec::Vec};

use fipe::{ir::Unit, vm::Fault};
use reovim_client_api::diagnostics::Diagnostic;
use reovim_kernel_interface::Error;

pub(super) fn diagnostic(
    unit: &Unit,
    offset: usize,
    text: &str,
    fault: &Fault,
) -> Result<Option<Diagnostic>, Error> {
    let tables = unit.tables();
    let namespace = unit.main.last().map(|&node| tables.nodes[node].namespace);
    if namespace != Some(fault.namespace) {
        return Ok(None);
    }
    let Some(from) = fault.span.start.checked_sub(offset) else {
        return Ok(None);
    };
    let Some(to) = fault.span.end.checked_sub(offset) else {
        return Ok(None);
    };
    if text.get(from..to).is_none() {
        return Ok(None);
    }
    let message = fault.reason.to_string();
    if message.len() > 4096 {
        return Err(Error::Invalid);
    }
    Ok(Some(Diagnostic {
        source: "fipe.run".into(),
        from: from as u64,
        to: to as u64,
        severity: 1,
        message,
        code: Vec::new(),
        related: Vec::new(),
    }))
}
