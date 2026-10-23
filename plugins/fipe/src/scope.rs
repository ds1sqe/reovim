//! The current host call's environment, shared with the env provider.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

#[derive(Clone, Default)]
pub struct Scope(Rc<RefCell<Vec<(String, String)>>>);

impl Scope {
    pub fn snapshot(&self) -> Vec<(String, String)> {
        self.0.borrow().clone()
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.0
            .borrow()
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }

    pub fn enter(&self, pairs: Vec<(String, String)>) -> Entered<'_> {
        let previous = self.0.borrow().clone();
        self.0.borrow_mut().extend(pairs);
        Entered { scope: self, previous }
    }
}

pub struct Entered<'a> {
    scope: &'a Scope,
    previous: Vec<(String, String)>,
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.scope.0.replace(core::mem::take(&mut self.previous));
    }
}

#[cfg(test)]
mod tests;
