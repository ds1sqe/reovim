//! Stage a named copy without flushing or publishing the shared Buffer.
use super::{
    Begun, Calls, Content, Destination, Editor, Error, Handle, Named, Rd,
    Rights, String, Vec, decode, ops, repeatable, rooted, status, store,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use reovim_client_api::draft;
use reovim_fs_api::creation;
use reovim_kernel_interface::Op;
use reovim_sdk::store::guarded;
use reovim_text_api::{bytes, text};

#[derive(Clone)]
pub(super) enum Image {
    Local(Rc<Vec<u8>>),
    /// The Buffer, and what its view changes that is not stored.
    Source(Rd, bytes::Snapshot, Vec<draft::SourceEdit>),
}

impl Image {
    fn len(&self) -> u64 {
        match self {
            Self::Local(bytes) => bytes.len() as u64,
            Self::Source(_, snapshot, _) => snapshot.length,
        }
    }

    fn chunk(&self, mut ctx: &dyn Calls, at: u64) -> Result<Vec<u8>, Error> {
        let len = (self.len() - at).min(65536);
        match self {
            Self::Local(bytes) => {
                let start = usize::try_from(at).map_err(|_| Error::Invalid)?;
                Ok(bytes[start..start + len as usize].to_vec())
            }
            Self::Source(rd, state, edits) => {
                let h = ctx.open(*rd, Rights::READ)?;
                let result = bytes::Call(&mut ctx, h).read(bytes::Read {
                    expected: state.revision,
                    at,
                    len: len as u32,
                });
                ops::close(ctx, h)?;
                let mut chunk = result?;
                laid_over(&mut chunk, at, edits);
                Ok(chunk)
            }
        }
    }
}

/// What of `edits` is in `chunk`, which starts at `at`.
fn laid_over(chunk: &mut [u8], at: u64, edits: &[draft::SourceEdit]) {
    let bytes = edits.iter().flat_map(|e| (e.at..).zip(&e.bytes));
    for (to, byte) in bytes {
        let local = to.checked_sub(at).map(usize::try_from);
        if let Some(Ok(local)) = local
            && let Some(slot) = chunk.get_mut(local)
        {
            *slot = *byte;
        }
    }
}

pub(super) struct CopyJob {
    image: Image,
    at: u64,
}

impl CopyJob {
    fn advance(
        &mut self,
        mut ctx: &dyn Calls,
        h: Handle,
    ) -> Result<bool, Error> {
        if self.at == self.image.len() {
            let sealed = store::staged::Call(&mut ctx, h).seal();
            return sealed.map(|()| true).map_err(repeatable);
        }
        let chunk = self.image.chunk(ctx, self.at)?;
        let length = chunk.len();
        let wrote = ops::write(ctx, h, self.at, chunk)?;
        if wrote == 0 || wrote as usize != length {
            return Err(Error::Invalid);
        }
        self.at += u64::from(wrote);
        Ok(false)
    }
}

/// The bytes that the draft behind `h` shows, as `source` has them.
/// `Busy` while an edit is on its way there, `Stale` after another one.
fn source_image(
    mut ctx: &dyn Calls,
    h: Handle,
    source: Rd,
) -> Result<Image, Error> {
    let status = draft::Call(&mut ctx, h).status()?;
    if status.pending || status.uncertain {
        return Err(Error::Busy);
    }
    let unstored = draft::Call(&mut ctx, h).source_edits()?;
    let over = ctx.open(source, Rights::READ)?;
    let snapshot = bytes::Call(&mut ctx, over).snapshot();
    ops::close(ctx, over)?;
    let snapshot = snapshot?;
    if snapshot.revision != unstored.revision {
        return Err(Error::Stale);
    }
    Ok(Image::Source(source, snapshot, unstored.edits))
}

/// Whether the refused text behind `h` may be one that nobody wrote. It
/// stands for the shared text no more than for a copy.
fn torn(mut ctx: &dyn Calls, draft: Rd, h: Handle) -> Result<bool, Error> {
    use reovim_client_api::outside;
    if !ops::info(ctx, draft)?.apis.contains(&outside::hash()) {
        return Ok(false);
    }
    let stands = outside::Call(&mut ctx, h).can_overwrite();
    Ok(stands == Err(Error::Unsupported))
}

impl Editor {
    /// Whether nothing of the text shown may be written, which the row says.
    pub(crate) fn tells_torn(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let stay = self.stay()?;
        let torn = self.refused(ctx)? && torn(ctx, stay.draft, stay.h)?;
        if torn {
            self.warn_stale(ctx, None)?;
        }
        Ok(torn)
    }

    pub(super) fn copy_draft(
        &self,
        mut ctx: &dyn Calls,
        name: &str,
        dest: Destination,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        if !stay.modifiable {
            return Err(Error::Denied);
        }
        // The mounted rows and the large-file notice are presentations.
        // Only the underlying Buffer can supply their file bytes.
        if let Some((_, mount)) = self.mounted_file(stay.draft) {
            return self.copy_source(ctx, name, dest, mount.buffer);
        }
        if !ops::info(ctx, stay.draft)?.apis.contains(&text::hash()) {
            let pointer = ops::lookup(ctx, stay.draft, "over")?;
            let over = decode(&ops::bytes(ctx, pointer)?)?;
            return self.copy_source(ctx, name, dest, over);
        }
        if self.tells_torn(ctx)? {
            return Ok(false);
        }
        let generation = draft::Call(&mut ctx, stay.h).generation()?;
        let mut bytes = ops::whole(ctx, stay.h)?;
        if draft::Call(&mut ctx, stay.h).generation()? != generation {
            return Err(Error::Stale);
        }
        if crate::needs_eol(&bytes) {
            bytes.push(b'\n');
        }
        self.copy_bytes(ctx, name, dest, bytes)
    }

    fn copy_source(
        &self,
        ctx: &dyn Calls,
        name: &str,
        dest: Destination,
        source: Rd,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        if self.refused(ctx)? {
            self.warn_stale(ctx, None)?;
            return Ok(false);
        }
        let h = stay.h;
        if source_image(ctx, h, source).is_err_and(|e| e == Error::Stale) {
            self.warn_stale(ctx, None)?;
            return Ok(false);
        }
        self.start_copy(ctx, name, (dest, None), move |ctx| {
            source_image(ctx, h, source)
        })
    }

    pub(crate) fn copy_bytes(
        &self,
        ctx: &dyn Calls,
        name: &str,
        dest: Destination,
        bytes: Vec<u8>,
    ) -> Result<bool, Error> {
        self.copy_over(ctx, name, (dest, None), bytes)
    }

    /// The same over a file of the version that is given, and no other.
    pub(super) fn copy_over(
        &self,
        ctx: &dyn Calls,
        name: &str,
        over: (Destination, Option<u64>),
        bytes: Vec<u8>,
    ) -> Result<bool, Error> {
        let image = Image::Local(Rc::new(bytes));
        self.start_copy(ctx, name, over, move |_| Ok(image.clone()))
    }

    fn start_copy(
        &self,
        ctx: &dyn Calls,
        name: &str,
        (dest, expected): (Destination, Option<u64>),
        image: impl Fn(&dyn Calls) -> Result<Image, Error> + 'static,
    ) -> Result<bool, Error> {
        if self.save_unfinished() {
            return Ok(false);
        }
        self.save_capacity()?;
        self.save_started(ctx)?;
        let (rd, file, made) = match dest {
            Destination::Existing(target) => (target, None, None),
            Destination::Missing(_) => match self.write_parent(ctx, name) {
                Ok((parent, file)) => {
                    (parent.dir, Some(String::from(file)), parent.first)
                }
                Err(line) => return self.directory_refused(ctx, line),
            },
        };
        let content = match dest {
            Destination::Missing(bang) => Content::New(bang),
            Destination::Existing(_) => Content::Bytes(rd),
        };
        let start = Box::new(move |ctx: &dyn Calls| {
            let image = image(ctx)?;
            let to = (rd, file.as_deref(), expected);
            let (job, held) = Self::begin_copy(ctx, to, image.len())?;
            let copy = Some(CopyJob { image, at: 0 });
            Ok(Begun { job, held, copy })
        });
        if !self.begin(ctx, start, content, None, made)? {
            return Ok(false);
        }
        // A file that is not there yet has only the name typed for it.
        let whole = self.new_name(ctx, name).ok().flatten();
        let whole = whole.map(|name| rooted(&name));
        if let Some(write) = self.writing.borrow_mut().as_mut() {
            let Named { relative, absolute } = &mut write.named;
            relative.get_or_insert_with(|| name.into());
            *absolute = absolute.take().or(whole);
        }
        Ok(true)
    }

    fn begin_copy(
        mut ctx: &dyn Calls,
        (rd, name, expected): (Rd, Option<&str>, Option<u64>),
        length: u64,
    ) -> Result<(Rd, Handle), Error> {
        let h = ctx.open(rd, Rights::WRITE | Rights::LINK)?;
        let job = match (name, expected) {
            (Some(name), _) => creation::Call(&mut ctx, h)
                .begin_new(creation::File { name: name.into(), length }),
            (None, Some(expected)) => guarded::Call(&mut ctx, h)
                .begin(guarded::Stage { expected, length }),
            (None, None) => {
                reovim_fs_api::copy::Call(&mut ctx, h).begin(length)
            }
        };
        // A job that never got its bytes writes nothing.
        let job = job.map_err(repeatable);
        let held = job.and_then(|rd| {
            let h =
                ctx.open(rd, Rights::READ | Rights::WRITE | Rights::LINK)?;
            Ok((rd, h))
        });
        let _ = ops::close(ctx, h);
        let (job, held) = held?;
        ops::ready(ctx.submit(Op::Watch { h: held, on: true }))
            .inspect_err(|_| ops::shut(ctx, &[held]))?;
        Ok((job, held))
    }

    pub(super) fn advance_copy(
        &self,
        ctx: &dyn Calls,
        held: Handle,
        content: Content,
        mut job: CopyJob,
    ) -> Result<store::Status, Error> {
        let current = status(ctx, held, content)?;
        if current.done {
            return Ok(current);
        }
        match job.advance(ctx, held) {
            Ok(true) => (),
            Ok(false) | Err(Error::Busy) => {
                let mut writing = self.writing.borrow_mut();
                writing.as_mut().ok_or(Error::Closed)?.copy = Some(job);
            }
            Err(error) => return Err(error),
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests;
