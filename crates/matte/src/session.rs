//! A model with its threads and memory, ready to run.
#![allow(unsafe_code)]

use crate::format::{Model, Op};
use crate::kernels::{self, Geom};
use crate::plan::{Plan, Step};
use crate::pool::{Pool, SyncPtr};
use crate::{Error, image};

/// Runs a model. Memory for one input size is kept from run to run.
pub struct Session {
    model: Model,
    pool: Pool,
    plan: Option<Plan>,
    arena: Vec<f32>,
    winograd: usize,
}

/// What `run` reports between layers: work done and in all, in
/// multiply-accumulates. Return `false` to stop the run.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

impl Session {
    /// A session with `threads` threads in all (1: the caller's alone).
    pub fn new(model: Model, threads: usize) -> Session {
        Session {
            model,
            pool: Pool::new(threads),
            plan: None,
            arena: Vec::new(),
            winograd: 4,
        }
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    /// Threads the session runs on.
    pub fn threads(&self) -> usize {
        self.pool.threads()
    }

    /// Bytes of working memory for the last input size (tensors, packed
    /// weights, scratch), not counting the model itself.
    pub fn arena_bytes(&self) -> usize {
        self.arena.len() * 4
    }

    /// The Winograd tile for 3x3 convolutions: 4 (the default, fastest
    /// measured), 2, or 0 for none. For benchmarks and tests.
    pub fn set_winograd(&mut self, m: usize) {
        self.winograd = m;
        self.forget_plan();
    }

    /// Drops the plan and its memory (the next run makes them again, with
    /// the kernel choices then in force).
    pub fn forget_plan(&mut self) {
        self.plan = None;
        self.arena = Vec::new();
    }

    /// The plan for a size (made and kept on first use).
    pub fn plan(&mut self, h: usize, w: usize) -> Result<&Plan, Error> {
        self.prepare(h, w)?;
        Ok(self.plan.as_ref().expect("prepared"))
    }

    fn prepare(&mut self, h: usize, w: usize) -> Result<(), Error> {
        if self.plan.as_ref().is_some_and(|p| p.size == (h, w)) {
            return Ok(());
        }
        self.plan = None;
        self.arena = Vec::new();
        let plan = Plan::new(&self.model, h, w, self.pool.threads(), self.winograd)?;
        let mut arena = Vec::new();
        arena
            .try_reserve_exact(plan.total_len)
            .map_err(|_| Error::OutOfMemory)?;
        arena.resize(plan.total_len, 0.0);
        self.arena = arena;
        self.plan = Some(plan);
        Ok(())
    }

    /// Removes the background: RGBA pixels in, an alpha mask (one byte a
    /// pixel, `w` x `h`) out. The model runs at `size` x `size` (0: the size
    /// it was trained at).
    pub fn mask_rgba(
        &mut self,
        rgba: &[u8],
        w: usize,
        h: usize,
        size: usize,
        progress: Progress,
    ) -> Result<Vec<u8>, Error> {
        if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(rgba.len()) {
            return Err(Error::BadInput);
        }
        let size = if size == 0 {
            self.model.train_size
        } else {
            size
        };
        self.prepare(size, size)?;
        let plan = self.plan.as_ref().expect("prepared");
        let arena = SyncPtr(self.arena.as_mut_ptr());
        // SAFETY: the plan's views lie inside the arena it was sized for.
        unsafe {
            kernels::zero_border(arena, &plan.input);
            image::preprocess(
                &self.pool,
                rgba,
                w,
                h,
                arena,
                &plan.input,
                self.model.mean,
                self.model.std,
            );
        }
        self.execute(progress)?;
        let plan = self.plan.as_ref().expect("prepared");
        // SAFETY: as above.
        Ok(unsafe {
            image::postprocess(
                &self.pool,
                SyncPtr(self.arena.as_mut_ptr()),
                &plan.output,
                w,
                h,
            )
        })
    }

    /// The model's output from the last run (`[h][w]`, before the mask is
    /// made from it), with its size.
    pub fn output(&self) -> Option<(Vec<f32>, usize, usize)> {
        let o = self.plan.as_ref()?.output;
        let mut out = Vec::with_capacity(o.h * o.w);
        for y in 0..o.h {
            for x in 0..o.w {
                out.push(self.arena[o.at(y as isize, x as isize)]);
            }
        }
        Some((out, o.h, o.w))
    }

    /// Runs the model on a normalised input, `[3][h][w]` (NCHW, as ONNX
    /// takes it), and returns the output `[h'][w']` with its size.
    pub fn infer_nchw(
        &mut self,
        input: &[f32],
        h: usize,
        w: usize,
        progress: Progress,
    ) -> Result<(Vec<f32>, usize, usize), Error> {
        if h.checked_mul(w).and_then(|n| n.checked_mul(3)) != Some(input.len()) {
            return Err(Error::BadInput);
        }
        self.prepare(h, w)?;
        let plan = self.plan.as_ref().expect("prepared");
        let v = plan.input;
        let arena = SyncPtr(self.arena.as_mut_ptr());
        // SAFETY: as in mask_rgba.
        unsafe { kernels::zero_border(arena, &v) };
        for y in 0..h {
            for x in 0..w {
                let at = v.at(y as isize, x as isize);
                for c in 0..3 {
                    self.arena[at + c] = input[(c * h + y) * w + x];
                }
            }
        }
        self.execute(progress)?;
        let plan = self.plan.as_ref().expect("prepared");
        let o = plan.output;
        let mut out = Vec::with_capacity(o.h * o.w);
        for y in 0..o.h {
            for x in 0..o.w {
                out.push(self.arena[o.at(y as isize, x as isize)]);
            }
        }
        Ok((out, o.h, o.w))
    }

    fn execute(&mut self, progress: Progress) -> Result<(), Error> {
        let plan = self.plan.as_ref().expect("prepared");
        let model = &self.model;
        let pool = &self.pool;
        let macs = model.macs(&plan.shapes);
        let total: u64 = macs.iter().sum();
        let mut done = 0u64;
        let base = self.arena.as_mut_ptr();
        let arena = SyncPtr(base);
        if !progress(0, total) {
            return Err(Error::Cancelled);
        }
        for (i, step) in plan.steps.iter().enumerate() {
            // SAFETY: the plan places every view, the packed weights and the
            // scratch inside the arena without overlaps among what a step
            // reads and writes.
            unsafe {
                match step {
                    Step::Conv {
                        op,
                        srcs,
                        nsrc,
                        out,
                        method,
                    } => {
                        let Op::Conv {
                            cin,
                            cout,
                            k,
                            stride,
                            dilation,
                            pad,
                            relu,
                            w,
                            b,
                            ..
                        } = model.ops[*op]
                        else {
                            unreachable!()
                        };
                        let g = Geom {
                            cin,
                            cout,
                            k,
                            stride,
                            dilation,
                            pad,
                            relu,
                        };
                        let per = cin * k * k;
                        let weights =
                            |co: usize, row: &mut [f32]| model.weights_into(w + co * per, row);
                        let bias = |row: &mut [f32]| match b {
                            Some(b) => model.weights_into(b, row),
                            None => row.fill(0.0),
                        };
                        let (plen, _) = kernels::conv_memory(*method, cin, cout, k, pool.threads());
                        let packed =
                            core::slice::from_raw_parts_mut(base.add(plan.packed_off), plen);
                        kernels::zero_border(arena, out);
                        kernels::conv(
                            pool,
                            arena,
                            &srcs[..*nsrc],
                            out,
                            &g,
                            *method,
                            &weights,
                            &bias,
                            packed,
                            plan.scratch_off,
                            plan.scratch_len,
                        );
                    }
                    Step::MaxPool { src, out } => {
                        kernels::zero_border(arena, out);
                        kernels::maxpool(pool, arena, src, out);
                    }
                    Step::Resize { src, out } => {
                        kernels::zero_border(arena, out);
                        kernels::resize(pool, arena, src, out);
                    }
                    Step::Add { a, b, out } => {
                        kernels::zero_border(arena, out);
                        kernels::add(pool, arena, a, b, out);
                    }
                    Step::Sigmoid { src, out } => {
                        kernels::zero_border(arena, out);
                        kernels::sigmoid(pool, arena, src, out);
                    }
                    Step::Relu { src, out } => {
                        kernels::zero_border(arena, out);
                        kernels::relu(pool, arena, src, out);
                    }
                    Step::Concat { a, b, out } => {
                        kernels::zero_border(arena, out);
                        kernels::concat(pool, arena, a, b, out);
                    }
                }
            }
            done += macs[plan.step_op[i]];
            if !progress(done, total) {
                return Err(Error::Cancelled);
            }
        }
        Ok(())
    }
}
