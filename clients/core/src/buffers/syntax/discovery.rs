//! Source metadata and optional syntax endpoint, one owned reply at a time.

use super::{Error, Handle, Notices, Op, Rd, Syntax, language};
use reovim_kernel_interface::Out;

enum Stage {
    Info,
    Lookup(usize, Rd),
    Watch,
    Done,
}

pub(in crate::buffers) struct Discovery {
    source: Rd,
    over: Rd,
    h: Handle,
    language: Option<&'static str>,
    endpoint: Option<Rd>,
    stage: Stage,
}

impl Discovery {
    pub(in crate::buffers) const fn new(
        source: Rd,
        over: Rd,
        h: Handle,
    ) -> Self {
        Self {
            source,
            over,
            h,
            language: None,
            endpoint: None,
            stage: Stage::Info,
        }
    }

    pub(in crate::buffers) fn operation(&self) -> Result<Op, Error> {
        match self.stage {
            Stage::Info => Ok(Op::Info { rd: self.source }),
            Stage::Lookup(index, rd) => {
                let name = ["module", "syntax", "open"][index].into();
                Ok(Op::Lookup { rd, name })
            }
            Stage::Watch => Ok(Op::Watch { h: self.h, on: true }),
            Stage::Done => Err(Error::Invalid),
        }
    }

    pub(in crate::buffers) fn received(
        &mut self,
        result: Result<Out, Error>,
    ) -> Result<bool, Error> {
        if matches!(self.stage, Stage::Lookup(..))
            && matches!(
                result,
                Err(Error::Invalid | Error::Gone | Error::Unsupported)
            )
        {
            self.stage = Stage::Done;
            return Ok(true);
        }
        match (&self.stage, result?) {
            (Stage::Info, Out::Info(info)) => {
                self.language = info.name.as_deref().and_then(language);
                self.stage = self
                    .language
                    .as_ref()
                    .map_or(Stage::Done, |_| Stage::Lookup(0, super::ROOT));
            }
            (Stage::Lookup(index, _), Out::Rd(rd)) => self.resolved(*index, rd),
            (Stage::Watch, Out::Unit) => self.stage = Stage::Done,
            _ => return Err(Error::Invalid),
        }
        Ok(matches!(self.stage, Stage::Done))
    }

    const fn resolved(&mut self, index: usize, rd: Rd) {
        if index == 2 {
            self.endpoint = Some(rd);
            self.stage = Stage::Watch;
        } else {
            self.stage = Stage::Lookup(index + 1, rd);
        }
    }

    pub(in crate::buffers) fn finish(
        self,
        ctx: &dyn reovim_kernel_interface::Calls,
        notices: &alloc::rc::Rc<Notices>,
    ) -> Result<Option<Syntax>, Error> {
        if !matches!(self.stage, Stage::Done) {
            return Err(Error::Busy);
        }
        if let (None, Some(language)) = (self.endpoint, self.language) {
            notices.missing(ctx, language, "syntax module missing");
        }
        Ok(self.endpoint.zip(self.language).map(|(endpoint, language)| {
            Syntax::new(endpoint, self.over, self.h, language, notices.clone())
        }))
    }
}
