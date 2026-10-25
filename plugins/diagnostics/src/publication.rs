//! Compose checked and read-only producer snapshots outside drawing.

use alloc::{format, string::String, vec::Vec};

use reovim_client_api::diagnostics::{self, Snapshot};
use reovim_kernel_interface::{Calls, Error, Rd, value};
use reovim_sdk::{Typed, cell, decode, encode, ops, walk::ROOT};

use crate::{FailureKind, Publication, Served, schedule, text};

pub fn publish(ctx: &dyn Calls, held: &mut Served) {
    if held.failure.as_ref().is_some_and(|f| f.kind == FailureKind::Check) {
        return;
    }
    let Some(checked) = &held.installed else { return };
    if checked.snapshot.version != held.generation
        || checked.options_version != held.options_version
    {
        return;
    }
    let inputs = inputs(ctx, held);
    if !held.unpublished
        && held.failure.is_none()
        && inputs.as_ref().is_ok_and(|inputs| {
            held.published.as_ref().is_some_and(|p| p.inputs == *inputs)
        })
    {
        return;
    }
    let result = inputs
        .map_err(|error| (error, "cannot resolve diagnostic sources".into()))
        .and_then(|inputs| assembled(ctx, held, inputs));
    match result {
        Ok(publication) => installed(ctx, held, publication),
        Err((error, message)) => {
            schedule::failure(
                ctx,
                held,
                FailureKind::Snapshot,
                error,
                &message,
            );
        }
    }
}

fn inputs(ctx: &dyn Calls, held: &Served) -> Result<Vec<(Rd, u64)>, Error> {
    if held.producer.snapshots.is_empty() {
        return Ok(Vec::new());
    }
    let name = ops::info(ctx, held.draft)?.name.ok_or(Error::Gone)?;
    held.producer
        .snapshots
        .iter()
        .map(|source| {
            let path = format!("{}/{name}/diagnostics", source.root);
            let rd = cell::resolve(ctx, ROOT, &path)?;
            Ok((rd, ops::info(ctx, rd)?.mtime))
        })
        .collect()
}

fn assembled(
    ctx: &dyn Calls,
    held: &Served,
    inputs: Vec<(Rd, u64)>,
) -> Result<Publication, (Error, String)> {
    let checked =
        held.installed.as_ref().ok_or((Error::Busy, String::new()))?;
    let mut snapshot = checked.snapshot.clone();
    for (source, &(rd, stamp)) in held.producer.snapshots.iter().zip(&inputs) {
        let next =
            snapshot_at(ctx, rd, stamp, held.generation).map_err(|error| {
                (error, format!("diagnostics from {}", source.name))
            })?;
        if snapshot.records.len() + next.records.len() > 64 {
            return Err((
                Error::Invalid,
                "diagnostics exceed 64 records".into(),
            ));
        }
        if next
            .records
            .iter()
            .any(|record| !schedule::valid(record, &checked.text, source.name))
        {
            return Err((
                Error::Invalid,
                format!("invalid diagnostics from {}", source.name),
            ));
        }
        snapshot.records.extend(next.records);
    }
    snapshot.records.sort_by(|a, b| {
        (a.from, a.to, a.severity, &a.source, &a.code, &a.message)
            .cmp(&(b.from, b.to, b.severity, &b.source, &b.code, &b.message))
    });
    let rendered = text::rendered(&held.path, &checked.text, &snapshot);
    Ok(Publication { snapshot, rendered, inputs })
}

fn snapshot_at(
    ctx: &dyn Calls,
    rd: Rd,
    stamp: u64,
    generation: u64,
) -> Result<Snapshot, Error> {
    let bytes = ops::call(
        ctx,
        rd,
        diagnostics::hash(),
        &diagnostics::decl().methods[0],
        encode(&()),
    )?;
    if !value::fits(&bytes, &Snapshot::ty()) {
        return Err(Error::Invalid);
    }
    let snapshot: Snapshot = decode(&bytes)?;
    if snapshot.version != generation || ops::info(ctx, rd)?.mtime != stamp {
        return Err(Error::Stale);
    }
    Ok(snapshot)
}

fn installed(ctx: &dyn Calls, held: &mut Served, publication: Publication) {
    let changed = held.failure.is_some()
        || held.unpublished
        || held.published.as_ref().is_none_or(|old| {
            old.snapshot != publication.snapshot
                || old.inputs != publication.inputs
        });
    held.published = Some(publication);
    held.unpublished = false;
    held.failure = None;
    if changed {
        schedule::changed(ctx, held);
    }
}
