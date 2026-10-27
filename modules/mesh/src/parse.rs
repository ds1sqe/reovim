//! Bounded pure geometry parsing; no context or Resource is consulted.
use alloc::{string::String, vec::Vec};
use reovim_mesh_api::{mesh, mesh_open};

struct Failure {
    line: u64,
    text: &'static str,
}

const fn failure(line: u64, text: &'static str) -> Failure {
    Failure { line, text }
}

pub const fn snapshot(capture: &mesh_open::Capture) -> mesh::Snapshot {
    mesh::Snapshot {
        source: capture.source,
        observed: capture.generation,
        accepted: 0,
        pending: false,
        valid: false,
        line: 0,
        error: String::new(),
        vertices: Vec::new(),
        faces: Vec::new(),
    }
}

pub fn parse(capture: &mesh_open::Capture) -> mesh::Snapshot {
    let mut model = snapshot(capture);
    match geometry(&capture.bytes, &mut model) {
        Ok(()) => {
            model.accepted = capture.generation;
            model.valid = true;
        }
        Err(error) => {
            model.line = error.line;
            model.error = error.text.into();
            model.vertices.clear();
            model.faces.clear();
        }
    }
    model
}

fn geometry(input: &[u8], model: &mut mesh::Snapshot) -> Result<(), Failure> {
    if input.len() > 1 << 20 {
        return Err(failure(0, "NoSpace: input exceeds 1 MiB"));
    }
    let text = core::str::from_utf8(input).map_err(|error| {
        let before = &input[..error.valid_up_to()];
        let line = before.split(|byte| *byte == b'\n').count();
        failure(line as u64, "invalid UTF-8")
    })?;
    for (index, line) in text.lines().enumerate() {
        record(line, index as u64 + 1, model)?;
    }
    Ok(())
}

fn record(
    text: &str,
    line: u64,
    model: &mut mesh::Snapshot,
) -> Result<(), Failure> {
    let text = text.split('#').next().unwrap_or("");
    let mut words = text.split_ascii_whitespace();
    let Some(kind) = words.next() else { return Ok(()) };
    let mut values = [""; 3];
    for value in &mut values {
        *value = words.next().ok_or_else(|| failure(line, "missing field"))?;
    }
    if words.next().is_some() {
        return Err(failure(line, "too many fields"));
    }
    match kind {
        "v" => vertex(values, line, model),
        "f" => face(values, line, model),
        _ => Err(failure(line, "unsupported record")),
    }
}

fn vertex(
    words: [&str; 3],
    line: u64,
    model: &mut mesh::Snapshot,
) -> Result<(), Failure> {
    if model.vertices.len() == 1024 {
        return Err(failure(line, "NoSpace: too many vertices"));
    }
    let [x, y, z] = words.map(|word| coordinate(word, line));
    model.vertices.push(mesh::Vertex { x: x?, y: y?, z: z? });
    Ok(())
}

fn coordinate(word: &str, line: u64) -> Result<f64, Failure> {
    let value: f64 =
        word.parse().map_err(|_| failure(line, "bad coordinate"))?;
    if !value.is_finite() || value.abs() > 1e6 {
        return Err(failure(line, "coordinate must be finite within +/-1e6"));
    }
    Ok(value)
}

fn face(
    words: [&str; 3],
    line: u64,
    model: &mut mesh::Snapshot,
) -> Result<(), Failure> {
    if model.faces.len() == 2048 {
        return Err(failure(line, "NoSpace: too many faces"));
    }
    let indices = words.map(|word| index(word, line, model.vertices.len()));
    let [a, b, c] = indices;
    model.faces.push(mesh::Face { a: a?, b: b?, c: c? });
    Ok(())
}

fn index(word: &str, line: u64, vertices: usize) -> Result<u32, Failure> {
    if !word.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(failure(line, "face index must be positive decimal"));
    }
    let index: u32 =
        word.parse().map_err(|_| failure(line, "bad face index"))?;
    if index == 0 || index as usize > vertices {
        return Err(failure(line, "face references an unknown earlier vertex"));
    }
    Ok(index - 1)
}
