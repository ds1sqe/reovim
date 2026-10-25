//! Current cell Faults through the shared diagnostics record and byte domain.

use alloc::vec::Vec;

use reovim_client_api::diagnostics::{self, Diagnostic, Snapshot};
use reovim_kernel_interface::{Calls, Error, Rd};

use crate::{Notebook, Served, Stored, source};

impl diagnostics::Api for Notebook {
    fn snapshot(&self, ctx: &dyn Calls, rd: Rd) -> Result<Snapshot, Error> {
        self.refresh_output(ctx, rd)?;
        let (draft, version, records) = {
            let served = self.served.borrow();
            let held = served
                .iter()
                .find(|it| it.diagnostics == rd)
                .ok_or(Error::Gone)?;
            (
                held.draft,
                held.source.as_ref().map(|s| s.generation),
                records(held)?,
            )
        };
        let generation = source::generation(ctx, draft)?;
        if version.is_some_and(|version| version != generation) {
            return Err(Error::Stale);
        }
        Ok(Snapshot { version: generation, records })
    }
}

fn records(held: &Served) -> Result<Vec<Diagnostic>, Error> {
    let mut records = Vec::new();
    for stored in held.runs.values() {
        append(&mut records, stored)?;
    }
    Ok(records)
}

fn append(records: &mut Vec<Diagnostic>, stored: &Stored) -> Result<(), Error> {
    if stored.stale || !stored.runtime_current {
        return Ok(());
    }
    for diagnostic in &stored.run.result.runtime {
        if records.len() == 64 {
            return Err(Error::Invalid);
        }
        let mut diagnostic = diagnostic.clone();
        if diagnostic.source != "fipe.run"
            || diagnostic.severity != 1
            || !diagnostic.code.is_empty()
            || !diagnostic.related.is_empty()
        {
            return Err(Error::Invalid);
        }
        let from =
            usize::try_from(diagnostic.from).map_err(|_| Error::Invalid)?;
        let to = usize::try_from(diagnostic.to).map_err(|_| Error::Invalid)?;
        if stored.text.get(from..to).is_none() {
            return Err(Error::Invalid);
        }
        diagnostic.from = stored
            .run
            .from
            .checked_add(diagnostic.from)
            .ok_or(Error::Invalid)?;
        diagnostic.to =
            stored.run.from.checked_add(diagnostic.to).ok_or(Error::Invalid)?;
        records.push(diagnostic);
    }
    Ok(())
}
