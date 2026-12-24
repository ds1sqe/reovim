//! Values crossing the Fipe/wire boundary, with run-owned resources.

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::OnceCell;
use core::fmt;

use fipe::ir::Tables;
use fipe::value::{Prelude, Record, Value};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights, Ty};
use reovim_sdk::dynamic::Value as Wire;
use reovim_sdk::ops;

#[derive(Debug, Eq, PartialEq)]
pub enum CallError {
    EndedRun,
    Refused(Error),
    /// Refused in words of its own.
    Said(String),
}

impl From<Error> for CallError {
    fn from(error: Error) -> Self {
        Self::Refused(error)
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EndedRun => {
                f.write_str("the resource belongs to a run that has ended")
            }
            Self::Refused(error) => write!(f, "{error:?}"),
            Self::Said(words) => f.write_str(words),
        }
    }
}

pub struct Resources<'a> {
    pub ctx: &'a dyn Calls,
    handles: Vec<Resource>,
    run: u32,
}

/// Run-owned handles without a borrowed Client context.
pub struct OwnedResources {
    handles: Vec<Resource>,
    run: u32,
}

enum Resource {
    Opened(Rd, Handle),
    /// Received while the Server was silent: opened by its first use.
    Unopened(Rd, OnceCell<Handle>),
    Stream(Rd),
    Transferred,
}

impl<'a> Resources<'a> {
    pub fn new(ctx: &'a dyn Calls, run: u32) -> Self {
        Self { ctx, handles: Vec::new(), run }
    }

    pub fn restore(ctx: &'a dyn Calls, owned: OwnedResources) -> Self {
        Self { ctx, handles: owned.handles, run: owned.run }
    }

    pub fn suspend(mut self) -> OwnedResources {
        OwnedResources {
            handles: core::mem::take(&mut self.handles),
            run: self.run,
        }
    }

    fn value(&self, index: usize) -> Result<Value, Error> {
        let index = u32::try_from(index).map_err(|_| Error::NoSpace)?;
        let bits = u64::from(self.run) << 32 | u64::from(index);
        Ok(Value::Int(i64::from_ne_bytes(bits.to_ne_bytes())))
    }

    pub fn received(&mut self, rd: Rd) -> Result<Value, Error> {
        if let Some(index) = self.handles.iter().position(|resource| {
            matches!(
                resource,
                Resource::Opened(at, _) | Resource::Unopened(at, _)
                    if *at == rd
            )
        }) {
            return self.value(index);
        }
        match self.open(rd) {
            Err(Error::Busy) => {
                let value = self.value(self.handles.len())?;
                self.handles.push(Resource::Unopened(rd, OnceCell::new()));
                Ok(value)
            }
            other => other,
        }
    }

    pub fn open(&mut self, rd: Rd) -> Result<Value, Error> {
        let value = self.value(self.handles.len())?;
        let h = opened(self.ctx, rd)?;
        self.handles.push(Resource::Opened(rd, h));
        Ok(value)
    }

    pub fn stream(&mut self, rd: Rd) -> Result<Value, Error> {
        let value = self.value(self.handles.len())?;
        self.handles.push(Resource::Stream(rd));
        Ok(value)
    }

    pub fn transfer(&mut self, value: &Value) -> Result<Rd, CallError> {
        let index = self.index(value)?;
        let resource = self.handles.get_mut(index).ok_or(Error::Invalid)?;
        let Resource::Stream(rd) = resource else {
            return Err(Error::Invalid.into());
        };
        let rd = *rd;
        *resource = Resource::Transferred;
        Ok(rd)
    }

    pub fn rd(&self, value: &Value) -> Result<Rd, Error> {
        match self.entry(value).map_err(|_| Error::Invalid)? {
            Resource::Opened(rd, _)
            | Resource::Unopened(rd, _)
            | Resource::Stream(rd) => Ok(*rd),
            Resource::Transferred => Err(Error::Invalid),
        }
    }

    pub fn handle(&self, value: &Value) -> Result<Handle, CallError> {
        match self.entry(value)? {
            Resource::Opened(_, handle) => Ok(*handle),
            Resource::Unopened(rd, late) => Ok(first_use(self.ctx, *rd, late)?),
            _ => Err(Error::Invalid.into()),
        }
    }

    fn entry(&self, value: &Value) -> Result<&Resource, CallError> {
        self.handles
            .get(self.index(value)?)
            .ok_or_else(|| Error::Invalid.into())
    }

    fn index(&self, value: &Value) -> Result<usize, CallError> {
        let Value::Int(token) = value else {
            return Err(Error::Invalid.into());
        };
        let bits = u64::from_ne_bytes(token.to_ne_bytes());
        if bits >> 32 != u64::from(self.run) {
            return Err(CallError::EndedRun);
        }
        usize::try_from(bits & u64::from(u32::MAX))
            .map_err(|_| Error::Invalid.into())
    }
}

impl Drop for Resources<'_> {
    fn drop(&mut self) {
        for resource in self.handles.drain(..) {
            retire(self.ctx, &resource);
        }
    }
}

fn first_use(
    ctx: &dyn Calls,
    rd: Rd,
    late: &OnceCell<Handle>,
) -> Result<Handle, Error> {
    if let Some(handle) = late.get() {
        return Ok(*handle);
    }
    let handle = opened(ctx, rd)?;
    Ok(*late.get_or_init(|| handle))
}

/// `rd` opened with the widest rights it gives.
fn opened(ctx: &dyn Calls, rd: Rd) -> Result<Handle, Error> {
    let mut answer = Err(Error::Denied);
    for rights in
        [Rights::READ.union(Rights::WRITE), Rights::READ, Rights::WRITE]
    {
        answer = ctx.open(rd, rights);
        if !matches!(answer, Err(Error::Denied | Error::Unsupported)) {
            break;
        }
    }
    answer
}

fn retire(ctx: &dyn Calls, resource: &Resource) {
    match resource {
        Resource::Opened(_, handle) => ops::shut(ctx, &[*handle]),
        Resource::Unopened(_, late) => {
            ops::shut(ctx, late.get().map_or(&[], core::slice::from_ref));
        }
        Resource::Stream(rd) => {
            if let Ok(handle) = ctx.open(*rd, Rights::READ) {
                ops::shut(ctx, &[handle]);
            }
        }
        Resource::Transferred => {}
    }
}

pub struct Mapping<'a, 'b> {
    pub tables: &'a Tables,
    pub home: &'a str,
    pub resources: &'a mut Resources<'b>,
}

impl Mapping<'_, '_> {
    pub fn lift(&mut self, ty: &Ty, value: Wire) -> Result<Value, Error> {
        let value = match (ty, value) {
            (Ty::Unit, Wire::Unit) => Value::Unit,
            (Ty::Bool, Wire::Bool(flag)) => {
                Prelude::new(self.tables).bool(flag)
            }
            (Ty::U8, Wire::U8(n)) => Value::Int(i64::from(n)),
            (Ty::U32, Wire::U32(n)) => Value::Int(i64::from(n)),
            (Ty::U64, Wire::U64(n)) => Value::integer(false, n.into()),
            (Ty::I64, Wire::I64(n)) => Value::Int(n),
            (Ty::F64, Wire::F64(n)) if n.is_finite() => Value::F64(n),
            (Ty::Utf8(_) | Ty::Rest(_), Wire::Utf8(s)) => Value::text(&s),
            (Ty::Bytes(_), Wire::Bytes(bytes)) => Value::bytes(&bytes),
            (Ty::Rd, Wire::Rd(rd)) => return self.resources.received(rd),
            (Ty::Array(_, item) | Ty::Sequence(_, item), Wire::Sequence(v)) => {
                let parts = v.into_iter().map(|v| self.lift(item, v));
                Value::seq(parts.collect::<Result<_, _>>()?)
            }
            (Ty::Record(name, fields), Wire::Record(values)) => {
                return self.lift_record(name, fields, values);
            }
            (Ty::Choice(name, fields), Wire::Choice(label, value)) => {
                return self.lift_choice(name, fields, &label, *value);
            }
            _ => return Err(Error::Invalid),
        };
        Ok(value)
    }

    pub fn to_wire(&self, ty: &Ty, value: &Value) -> Result<Wire, Error> {
        let invalid = |_| Error::Invalid;
        let value = match (ty, value) {
            (Ty::Unit, Value::Unit) => Wire::Unit,
            (Ty::Bool, Value::Record(record)) => self.boolean(record)?,
            (Ty::U8, Value::Int(n)) => {
                Wire::U8((*n).try_into().map_err(invalid)?)
            }
            (Ty::U32, Value::Int(n)) => {
                Wire::U32((*n).try_into().map_err(invalid)?)
            }
            (Ty::U64, value) => Wire::U64(unsigned(value)?),
            (Ty::I64, Value::Int(n)) => Wire::I64(*n),
            (Ty::F64, Value::F64(n)) if n.is_finite() => Wire::F64(*n),
            (Ty::Utf8(_) | Ty::Rest(_), Value::Text(s)) => {
                Wire::Utf8(s.as_ref().clone())
            }
            (Ty::Bytes(_), Value::Seq(values)) => {
                let bytes = values
                    .iter()
                    .map(|v| u8::try_from(unsigned(v)?).map_err(invalid));
                Wire::Bytes(bytes.collect::<Result<_, _>>()?)
            }
            (Ty::Rd, value) => Wire::Rd(self.resources.rd(value)?),
            (
                Ty::Array(_, item) | Ty::Sequence(_, item),
                Value::Seq(values),
            ) => {
                let parts = values.iter().map(|v| self.to_wire(item, v));
                Wire::Sequence(parts.collect::<Result<_, _>>()?)
            }
            (Ty::Record(name, fields), Value::Record(record)) => {
                self.lower_record(name, fields, record)?
            }
            (Ty::Choice(name, fields), Value::Record(record)) => {
                self.lower_choice(name, fields, record)?
            }
            _ => return Err(Error::Invalid),
        };
        // Bounds belong to the wire contract even when Fipe erased them.
        reovim_sdk::dynamic::encode(ty, &value)?;
        Ok(value)
    }

    fn lift_record(
        &mut self,
        name: &str,
        fields: &[reovim_kernel_interface::Field],
        values: Vec<(String, Wire)>,
    ) -> Result<Value, Error> {
        if fields.len() != values.len() {
            return Err(Error::Invalid);
        }
        let parts = fields
            .iter()
            .zip(values)
            .map(|(field, (n, v))| {
                (field.name == n).then_some(()).ok_or(Error::Invalid)?;
                self.lift(&field.ty, v)
            })
            .collect::<Result<_, _>>()?;
        self.record(name, 0, parts)
    }

    fn lift_choice(
        &mut self,
        name: &str,
        fields: &[reovim_kernel_interface::Field],
        label: &str,
        value: Wire,
    ) -> Result<Value, Error> {
        if name == "prelude.Result"
            && fields.len() == 2
            && fields[0].name == "Ok"
            && fields[1].name == "Err"
        {
            let index = fields
                .iter()
                .position(|field| field.name == label)
                .ok_or(Error::Invalid)?;
            let value = self.lift(&fields[index].ty, value)?;
            return Ok(Value::Record(Rc::new(Record {
                meaning: Prelude::new(self.tables)
                    .result
                    .ok_or(Error::Invalid)?,
                constructor: index,
                fields: alloc::vec![value],
            })));
        }
        let index = fields
            .iter()
            .position(|f| f.name == label)
            .ok_or(Error::Invalid)?;
        let value = self.lift(&fields[index].ty, value)?;
        let meaning = self.meaning(name)?;
        let constructor = self.tables.meanings[meaning]
            .constructors
            .get(index)
            .ok_or(Error::Invalid)?;
        let values = if constructor.fields.is_empty() && value == Value::Unit {
            Vec::new()
        } else {
            alloc::vec![value]
        };
        self.record(name, index, values)
    }

    fn boolean(&self, record: &Record) -> Result<Wire, Error> {
        if Some(record.meaning) != Prelude::new(self.tables).bool
            || record.constructor > 1
            || !record.fields.is_empty()
        {
            return Err(Error::Invalid);
        }
        Ok(Wire::Bool(record.constructor == 0))
    }

    fn lower_record(
        &self,
        name: &str,
        fields: &[reovim_kernel_interface::Field],
        record: &Record,
    ) -> Result<Wire, Error> {
        self.check_record(name, record)?;
        if record.constructor != 0 || fields.len() != record.fields.len() {
            return Err(Error::Invalid);
        }
        let values = fields
            .iter()
            .zip(&record.fields)
            .map(|(f, v)| Ok((f.name.clone(), self.to_wire(&f.ty, v)?)))
            .collect::<Result<_, Error>>()?;
        Ok(Wire::Record(values))
    }

    fn lower_choice(
        &self,
        name: &str,
        fields: &[reovim_kernel_interface::Field],
        record: &Record,
    ) -> Result<Wire, Error> {
        self.check_record(name, record)?;
        let field = fields.get(record.constructor).ok_or(Error::Invalid)?;
        let value = match record.fields.as_slice() {
            [] if field.ty == Ty::Unit => Wire::Unit,
            [value] => self.to_wire(&field.ty, value)?,
            _ => return Err(Error::Invalid),
        };
        Ok(Wire::Choice(field.name.clone(), Box::new(value)))
    }

    fn meaning(&self, name: &str) -> Result<usize, Error> {
        let (api, label) = name.rsplit_once('.').ok_or(Error::Invalid)?;
        let namespace = if self.home.is_empty() {
            api.into()
        } else {
            format!("{}.{api}", self.home)
        };
        self.tables
            .meanings
            .iter()
            .position(|m| {
                m.label == label
                    && namespace_matches(
                        &self.tables.namespaces[m.namespace],
                        &namespace,
                        self.home.is_empty(),
                    )
            })
            .ok_or(Error::Invalid)
    }

    fn record(
        &self,
        name: &str,
        constructor: usize,
        fields: Vec<Value>,
    ) -> Result<Value, Error> {
        Ok(Value::Record(Rc::new(Record {
            meaning: self.meaning(name)?,
            constructor,
            fields,
        })))
    }

    fn check_record(&self, name: &str, record: &Record) -> Result<(), Error> {
        if record.meaning != self.meaning(name)? {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

fn namespace_matches(found: &str, wanted: &str, exported: bool) -> bool {
    found == wanted
        || exported
            && found.strip_suffix(wanted).is_some_and(|home| {
                matches!(
                    home,
                    "client." | "text." | "search." | "spell." | "sdk."
                )
            })
}

pub fn unsigned(value: &Value) -> Result<u64, Error> {
    match value {
        Value::Int(n) => (*n).try_into().map_err(|_| Error::Invalid),
        Value::Big(n) if !n.negative => {
            n.magnitude.to_u64().ok_or(Error::Invalid)
        }
        _ => Err(Error::Invalid),
    }
}

#[cfg(test)]
mod tests;
