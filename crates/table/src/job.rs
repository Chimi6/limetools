//! Long work, done a piece at a time.

use crate::distinct::Distinct;
use crate::{Result, Table};

/// What a job makes.
pub enum Output {
    Table(Table),
    Distinct(Distinct),
    /// A small answer as JSON.
    Json(String),
}

/// Work cut into pieces of at most about a chunk of rows.
pub trait Work {
    /// Does one piece; true when that was the last.
    fn step(&mut self) -> Result<bool>;
    /// 0 to 1.
    fn progress(&self) -> f32;
    /// The result, and how many shown cells (or rows) changed.
    fn finish(self: Box<Self>) -> Result<(Output, u64)>;
}

pub struct Job {
    work: Option<Box<dyn Work>>,
    done: bool,
}

impl Job {
    pub fn new(work: impl Work + 'static) -> Job {
        Job {
            work: Some(Box::new(work)),
            done: false,
        }
    }

    pub fn step(&mut self) -> Result<bool> {
        if !self.done
            && let Some(w) = &mut self.work
        {
            self.done = w.step()?;
        }
        Ok(self.done)
    }

    pub fn progress(&self) -> f32 {
        match &self.work {
            Some(w) if !self.done => w.progress().clamp(0.0, 1.0),
            _ => 1.0,
        }
    }

    /// The result; an error before the last step or a second time.
    pub fn finish(&mut self) -> Result<(Output, u64)> {
        if !self.done {
            return Err(crate::Error::BadOptions);
        }
        self.work.take().ok_or(crate::Error::BadHandle)?.finish()
    }

    /// Steps to the end.
    pub fn run(mut self) -> Result<(Output, u64)> {
        while !self.step()? {}
        self.finish()
    }

    pub fn table(self) -> Result<Table> {
        match self.run()?.0 {
            Output::Table(t) => Ok(t),
            _ => Err(crate::Error::BadOptions),
        }
    }
}

pub(crate) fn part(done: usize, of: usize) -> f32 {
    if of == 0 {
        1.0
    } else {
        done as f32 / of as f32
    }
}

/// Progress over columns, `at` of `n` rows into the `c`-th of `cols`.
pub(crate) fn across(c: usize, cols: usize, at: usize, n: usize) -> f32 {
    if cols == 0 {
        1.0
    } else {
        (c as f32 + part(at, n)) / cols as f32
    }
}
