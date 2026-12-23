//! Runs a checked network on one thread. Weights are packed for the
//! kernels when the network is loaded, and the memory for its tensors is
//! made then too, so a run allocates nothing of the network's size.
#![allow(unsafe_code)]

use crate::Error;
use crate::format::{Act, Net, Op, Shape};
use crate::plan::Plan;
use matte::kernels::{self, gemm};
use matte::plan::View;
use matte::pool::{Pool, SyncPtr};
use matte::simd::V;

pub struct Runner {
    ops: Vec<Op>,
    plan: Plan,
    /// Per op: a convolution's packed weights, or a depthwise one's bias and
    /// taps; empty for the rest.
    packed: Vec<Vec<f32>>,
    arena: Vec<f32>,
    pool: Pool,
    pub input: Shape,
    pub output: Shape,
}

fn floats(n: usize) -> Result<Vec<f32>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)?;
    v.resize(n, 0.0);
    Ok(v)
}

/// The most the packed weights of all ops may take, in floats (192 MB). Ops
/// may share weights in the file, but each packs its own copy of them.
pub const MAX_PACKED: usize = 48 << 20;

/// Room for `n` packed weights, taken from what is `left`.
fn packed_room(n: usize, left: &mut usize) -> Result<Vec<f32>, Error> {
    *left = left.checked_sub(n).ok_or(Error::OutOfMemory)?;
    floats(n)
}

fn geom(a: Shape, o: Shape, win: crate::format::Window, relu: bool) -> gemm::Geom {
    gemm::Geom {
        cin: a.c,
        cout: o.c,
        k: win.k,
        stride: win.stride,
        dilation: 1,
        pad: win.top,
        relu,
    }
}

impl Runner {
    pub fn new(net: &Net) -> Result<Runner, Error> {
        let plan = Plan::new(net)?;
        let pool = Pool::new(1);
        let mut packed = Vec::with_capacity(net.ops.len());
        let mut left = MAX_PACKED;
        for (i, op) in net.ops.iter().enumerate() {
            let (s, o) = (net.shapes[op.inputs().0[0]], net.shapes[i + 1]);
            packed.push(match *op {
                Op::Conv { win, w, bias, .. } => {
                    if win.top != win.left {
                        // The kernel takes one padding for both ways, and
                        // every picture here is as wide as it is high.
                        return Err(Error::BadModel("padding differs across and down"));
                    }
                    let g = geom(s, o, win, false);
                    let mut p = packed_room(gemm::gemm_packed_len(&g), &mut left)?;
                    let per = s.c * win.k * win.k;
                    gemm::pack_gemm(
                        &pool,
                        &g,
                        &|co, row| net.weights_into(w + co * per, row),
                        &|row| net.weights_into(bias, row),
                        &mut p,
                    );
                    p
                }
                Op::Depthwise { win, w, bias, .. } => {
                    // Bias, then for each tap a value per channel.
                    let taps = win.k * win.k;
                    let mut p = packed_room(s.c * (taps + 1), &mut left)?;
                    net.weights_into(bias, &mut p[..s.c]);
                    let mut row = [0f32; 25];
                    for c in 0..s.c {
                        net.weights_into(w + c * taps, &mut row[..taps]);
                        for (t, v) in row[..taps].iter().enumerate() {
                            p[(t + 1) * s.c + c] = *v;
                        }
                    }
                    p
                }
                _ => Vec::new(),
            });
        }
        Ok(Runner {
            arena: floats(plan.len)?,
            ops: net.ops.clone(),
            plan,
            packed,
            pool,
            input: net.shapes[0],
            output: net.output(),
        })
    }

    /// Bytes held: tensors and packed weights.
    pub fn bytes(&self) -> usize {
        4 * (self.arena.len() + self.packed.iter().map(Vec::len).sum::<usize>())
    }

    /// Runs the network. `fill` writes row `y` of the input (`w * c`
    /// values); the output is given back row after row.
    pub fn run(&mut self, fill: &mut dyn FnMut(usize, &mut [f32]), out: &mut Vec<f32>) {
        let input = self.plan.views[0];
        for y in 0..input.h {
            let at = input.at(y as isize, 0);
            fill(y, &mut self.arena[at..at + input.w * input.c]);
        }
        let arena = SyncPtr(self.arena.as_mut_ptr());
        // SAFETY: `Plan` puts every view, with its border, inside the arena,
        // and no view overlaps another alive at the same op.
        unsafe { kernels::zero_border(arena, &input) };
        for (i, op) in self.ops.iter().enumerate() {
            let o = self.plan.views[i + 1];
            let (ins, _) = op.inputs();
            let (a, b) = (self.plan.views[ins[0]], self.plan.views[ins[1]]);
            // SAFETY: as above; `format` checked the shapes each op needs,
            // and `Plan` gave `a` the border its window reads.
            unsafe {
                match *op {
                    Op::Conv { win, act, .. } => {
                        let g = gemm::Geom {
                            cin: a.c,
                            cout: o.c,
                            k: win.k,
                            stride: win.stride,
                            dilation: 1,
                            pad: win.top,
                            relu: act != Act::None,
                        };
                        gemm::conv_gemm(&self.pool, arena, &[a], &o, &g, self.packed[i].as_ptr());
                        if act == Act::Relu6 {
                            clamp(arena, &o, act);
                        }
                    }
                    Op::Depthwise { win, act, .. } => {
                        depthwise(arena, &a, &o, win, &self.packed[i]);
                        clamp(arena, &o, act);
                    }
                    Op::Add { act, .. } => {
                        kernels::add(&self.pool, arena, &a, &b, &o);
                        clamp(arena, &o, act);
                    }
                    Op::Mul { act, .. } => {
                        mul(arena, &a, &b, &o);
                        clamp(arena, &o, act);
                    }
                    Op::Mean { .. } => mean(arena, &a, &o),
                    Op::Sigmoid { .. } => kernels::sigmoid(&self.pool, arena, &a, &o),
                    Op::Resize { .. } => kernels::resize(&self.pool, arena, &a, &o),
                    Op::Concat { .. } => kernels::concat(&self.pool, arena, &a, &b, &o),
                }
                kernels::zero_border(arena, &o);
            }
        }
        let o = self.plan.views[self.ops.len()];
        out.clear();
        for y in 0..o.h {
            let at = o.at(y as isize, 0);
            out.extend_from_slice(&self.arena[at..at + o.w * o.c]);
        }
    }
}

/// Lane-wise minimum, from the kernels' maximum.
#[inline(always)]
fn min(x: V, m: V) -> V {
    let z = V::zero();
    z.sub(z.sub(x).max(z.sub(m)))
}

/// Applies an activation in place.
///
/// # Safety
/// `arena` holds the view.
unsafe fn clamp(arena: SyncPtr, v: &View, act: Act) {
    if act == Act::None {
        return;
    }
    let n = v.w * v.c;
    let six = V::splat(6.0);
    for y in 0..v.h {
        // SAFETY: row y of the view is n floats.
        unsafe {
            let p = arena.get().add(v.at(y as isize, 0));
            let mut k = 0;
            while k + 4 <= n {
                let mut x = V::load(p.add(k)).max(V::zero());
                if act == Act::Relu6 {
                    x = min(x, six);
                }
                x.store(p.add(k));
                k += 4;
            }
            while k < n {
                let x = (*p.add(k)).max(0.0);
                *p.add(k) = if act == Act::Relu6 { x.min(6.0) } else { x };
                k += 1;
            }
        }
    }
}

/// Depthwise convolution: each channel by its own kernel. Four pixels'
/// worth of one group of channels stays in registers through the taps.
///
/// # Safety
/// `arena` holds the views, `a` with the border `win` reads; `p` is the
/// bias and then the taps, `c` values each.
unsafe fn depthwise(arena: SyncPtr, a: &View, o: &View, win: crate::format::Window, p: &[f32]) {
    let c = a.c;
    let taps = win.k * win.k;
    assert!(p.len() == c * (taps + 1) && o.c == c);
    let mut off = [0isize; 25];
    for (t, v) in off[..taps].iter_mut().enumerate() {
        *v = ((t / win.k) * a.row() + (t % win.k) * c) as isize;
    }
    for y in 0..o.h {
        let iy = (y * win.stride) as isize - win.top as isize;
        for x in 0..o.w {
            let ix = (x * win.stride) as isize - win.left as isize;
            // SAFETY: the window at (iy, ix) lies in the view and its border.
            unsafe {
                let src = arena.get().add(a.at(iy, ix)) as *const f32;
                let dst = arena.get().add(o.at(y as isize, x as isize));
                let mut k = 0;
                while k + 16 <= c {
                    group::<4>(src.add(k), dst.add(k), p.as_ptr().add(k), &off[..taps], c);
                    k += 16;
                }
                while k + 4 <= c {
                    group::<1>(src.add(k), dst.add(k), p.as_ptr().add(k), &off[..taps], c);
                    k += 4;
                }
                while k < c {
                    let mut s = p[k];
                    for (t, &d) in off[..taps].iter().enumerate() {
                        s += *src.offset(d).add(k) * p[(t + 1) * c + k];
                    }
                    *dst.add(k) = s;
                    k += 1;
                }
            }
        }
    }
}

/// `N` vectors of channels of one output pixel.
///
/// # Safety
/// As `depthwise`: 4 N channels are left from here.
#[inline(always)]
unsafe fn group<const N: usize>(
    src: *const f32,
    dst: *mut f32,
    p: *const f32,
    off: &[isize],
    c: usize,
) {
    // SAFETY: the caller's contract.
    unsafe {
        let mut acc = [V::zero(); N];
        for (j, v) in acc.iter_mut().enumerate() {
            *v = V::load(p.add(4 * j));
        }
        let mut w = p;
        for &d in off {
            w = w.add(c);
            let s = src.offset(d);
            for (j, v) in acc.iter_mut().enumerate() {
                *v = v.madd(V::load(s.add(4 * j)), V::load(w.add(4 * j)));
            }
        }
        for (j, v) in acc.iter().enumerate() {
            v.store(dst.add(4 * j));
        }
    }
}

/// `a * b`, where `b` may be one pixel for all.
///
/// # Safety
/// `arena` holds the views; `b` is of `a`'s size or 1 x 1, of its channels.
unsafe fn mul(arena: SyncPtr, a: &View, b: &View, o: &View) {
    for y in 0..a.h {
        for x in 0..a.w {
            let (by, bx) = if (b.h, b.w) == (a.h, a.w) {
                (y, x)
            } else {
                (0, 0)
            };
            // SAFETY: one pixel of `c` values in each view.
            unsafe {
                let base = arena.get();
                let pa = base.add(a.at(y as isize, x as isize));
                let pb = base.add(b.at(by as isize, bx as isize));
                let po = base.add(o.at(y as isize, x as isize));
                for k in 0..a.c {
                    *po.add(k) = *pa.add(k) * *pb.add(k);
                }
            }
        }
    }
}

/// The mean over the picture, summed in f64 a row at a time.
///
/// # Safety
/// `arena` holds the views; `o` is one pixel of `a`'s channels.
unsafe fn mean(arena: SyncPtr, a: &View, o: &View) {
    for c in 0..a.c {
        let mut sum = 0f64;
        for y in 0..a.h {
            for x in 0..a.w {
                // SAFETY: inside the view.
                sum += unsafe { *arena.get().add(a.at(y as isize, x as isize) + c) } as f64;
            }
        }
        // SAFETY: inside the view.
        unsafe { *arena.get().add(o.at(0, 0) + c) = (sum / (a.h * a.w) as f64) as f32 };
    }
}
