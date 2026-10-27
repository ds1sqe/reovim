//! Selection holds the successful hunk result through mutation completion.

use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::ops;

use crate::{
    Git,
    job::{Action, Answer, Job},
    repository,
};

impl Git {
    pub(super) fn action(
        &self,
        ctx: &dyn Calls,
        repo: Rd,
        selected: &repository::Hunk,
        reset: bool,
    ) -> Result<Rd, Error> {
        let (file, snapshot, hunk) = self.selection(repo, selected)?;
        if reset {
            let handle = ctx.open(file.buffer, Rights::WRITE)?;
            ops::close(ctx, handle)?;
        }
        let input = ctx.open(selected.result, Rights::READ)?;
        let root = match self.query(
            ctx,
            repo,
            if reset { 8 } else { 7 },
            Some(file),
        ) {
            Ok(root) => root,
            Err(error) => {
                let _ = ops::close(ctx, input);
                return Err(error);
            }
        };
        let mut state = self.state.borrow_mut();
        let cwd = state.repos.get(&repo).ok_or(Error::Gone)?.cwd.clone();
        let result = state.results.get_mut(&root).ok_or(Error::Gone)?;
        result.input = Some(input);
        result.selected = Some(Action::new(
            Job::new(self.process.clone(), cwd, result.file.clone()),
            snapshot,
            hunk,
            reset,
            self.index.clone(),
        ));
        Ok(root)
    }
    fn selection(
        &self,
        repo: Rd,
        selected: &repository::Hunk,
    ) -> Result<
        (
            repository::File,
            alloc::rc::Rc<crate::job::Snapshot>,
            crate::result::Hunk,
        ),
        Error,
    > {
        let state = self.state.borrow();
        let source = state.results.get(&selected.result).ok_or(Error::Gone)?;
        if source.repo != repo || source.state.kind != 4 {
            return Err(Error::Invalid);
        }
        if !source.state.ready {
            return Err(Error::Busy);
        }
        let Some(Answer::File { snapshot, hunks, .. }) = &source.answer else {
            return Err(Error::Invalid);
        };
        let hunk = hunks
            .iter()
            .find(|h| h.id == selected.id)
            .ok_or(Error::Invalid)?
            .clone();
        let file = source.file.as_ref().ok_or(Error::Invalid)?.0.clone();
        Ok((file, snapshot.clone(), hunk))
    }
}
