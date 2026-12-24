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
    outputs: Vec<usize>,
    pub input: Shape,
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
                Op::Prelu { w, .. } => {
                    let mut p = packed_room(s.c, &mut left)?;
                    net.weights_into(w, &mut p);
                    p
                }
                Op::Double { w, bias, .. } => {
                    // Bias, then for each tap and channel out the channels in.
                    let mut p = packed_room(o.c * (1 + 4 * s.c), &mut left)?;
                    net.weights_into(bias, &mut p[..o.c]);
                    let mut four = [0f32; 4];
                    for co in 0..o.c {
                        for ci in 0..s.c {
                            net.weights_into(w + (co * s.c + ci) * 4, &mut four);
                            for (t, v) in four.iter().enumerate() {
                                p[o.c + (t * o.c + co) * s.c + ci] = *v;
                            }
                        }
                    }
                    p
                }
                Op::Add { .. }
                | Op::Mul { .. }
                | Op::Mean { .. }
                | Op::Sigmoid { .. }
                | Op::Resize { .. }
                | Op::Concat { .. }
                | Op::Widen { .. }
                | Op::MaxPool { .. }
                | Op::Repeat { .. }
                | Op::Pool { .. }
                | Op::Spread { .. } => Vec::new(),
            });
        }
        Ok(Runner {
            arena: floats(plan.len)?,
            ops: net.ops.clone(),
            plan,
            packed,
            pool,
            outputs: net.outputs.clone(),
            input: net.shapes[0],
        })
    }

    /// Makes room for the same network at another size (`Net::sized` of the
    /// same file). Weights stay as they are packed; memory only grows.
    pub fn resize(&mut self, net: &Net) -> Result<(), Error> {
        if net.ops.len() != self.ops.len() || net.shapes[0].c != self.input.c {
            return Err(Error::BadModel("another network"));
        }
        let plan = Plan::new(net)?;
        if plan.len > self.arena.len() {
            // The old room goes first: a page rarely has space for both.
            self.arena = Vec::new();
            self.arena = floats(plan.len)?;
        }
        self.ops.clone_from(&net.ops);
        self.plan = plan;
        self.input = net.shapes[0];
        Ok(())
    }

    /// Bytes held: tensors and packed weights.
    pub fn bytes(&self) -> usize {
        4 * (self.arena.len() + self.packed.iter().map(Vec::len).sum::<usize>())
    }

    /// Runs the network. `fill` writes row `y` of the input (`w * c`
    /// values). `read` then gives the outputs. Nothing is allocated.
    pub fn run(&mut self, fill: &mut dyn FnMut(usize, &mut [f32])) {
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
                            relu: matches!(act, Act::Relu | Act::Relu6),
                        };
                        gemm::conv_gemm(&self.pool, arena, &[a], &o, &g, self.packed[i].as_ptr());
                        if act != Act::Relu {
                            activate(arena, &o, act);
                        }
                    }
                    Op::Depthwise { win, act, .. } => {
                        depthwise(arena, &a, &o, win, &self.packed[i]);
                        activate(arena, &o, act);
                    }
                    Op::Add { act, .. } => {
                        kernels::add(&self.pool, arena, &a, &b, &o);
                        activate(arena, &o, act);
                    }
                    Op::Mul { act, .. } => {
                        mul(arena, &a, &b, &o);
                        activate(arena, &o, act);
                    }
                    Op::Mean { .. } => mean(arena, &a, &o),
                    Op::Sigmoid { .. } => kernels::sigmoid(&self.pool, arena, &a, &o),
                    Op::Resize { .. } => kernels::resize(&self.pool, arena, &a, &o),
                    Op::Concat { .. } => kernels::concat(&self.pool, arena, &a, &b, &o),
                    Op::Prelu { .. } => prelu(arena, &a, &o, &self.packed[i]),
                    Op::Widen { .. } => widen(arena, &a, &o),
                    Op::MaxPool { .. } => kernels::maxpool(&self.pool, arena, &a, &o),
                    Op::Repeat { by, .. } => repeat(arena, &a, &o, by),
                    Op::Pool { h, w, .. } => pool_mean(arena, &a, &o, h, w),
                    Op::Spread { .. } => spread(arena, &a, &o),
                    Op::Double { act, .. } => {
                        double(arena, &a, &o, &self.packed[i]);
                        activate(arena, &o, act);
                    }
                }
                kernels::zero_border(arena, &o);
            }
        }
    }

    /// Output number `k` of the last run, row after row. `out` is emptied
    /// first and grows only the first time.
    pub fn read(&self, k: usize, out: &mut Vec<f32>) {
        let o = self.plan.views[self.outputs[k]];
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

/// Abramowitz and Stegun's 7.1.28:
/// `erf(x) = 1 - 1 / (1 + a1 x + ... + a6 x^6)^16` for `x >= 0`, right to 3e-7.
const ERF: [f32; 6] = [
    0.070_523_08,
    0.042_282_01,
    0.009_270_527,
    0.000_152_014_3,
    0.000_276_567_2,
    0.000_043_063_8,
];

/// `x / 2 * (1 + erf(x / sqrt 2))`: with `erf` odd, half of `x + |x| erf(|x| / sqrt 2)`.
#[inline(always)]
fn gelu(x: V) -> V {
    let one = V::splat(1.0);
    let size = x.max(V::zero().sub(x));
    let u = size.mul(V::splat(core::f32::consts::FRAC_1_SQRT_2));
    let mut p = V::splat(ERF[5]);
    for a in ERF[..5].iter().rev() {
        p = V::splat(*a).madd(p, u);
    }
    p = one.madd(p, u);
    for _ in 0..4 {
        p = p.mul(p);
    }
    // Far out `p` is past every float, and its inverse the zero it should be.
    let erf = one.sub(one.div(p));
    x.madd(size, erf).mul(V::splat(0.5))
}

/// `x * slope + 0.5`, held to 0..1.
#[inline(always)]
fn hard_sigmoid(x: V, slope: f32) -> V {
    let y = V::splat(0.5).madd(x, V::splat(slope));
    min(y.max(V::zero()), V::splat(1.0))
}

/// Applies an activation in place (nothing for none).
///
/// # Safety
/// `arena` holds the view.
unsafe fn activate(arena: SyncPtr, v: &View, act: Act) {
    let (six, three, sixth) = (V::splat(6.0), V::splat(3.0), V::splat(1.0 / 6.0));
    // SAFETY: the caller's contract.
    unsafe {
        match act {
            Act::None => {}
            Act::Relu => each(arena, v, |x| x.max(V::zero())),
            Act::Relu6 => each(arena, v, |x| min(x.max(V::zero()), six)),
            Act::HardSwish => each(arena, v, |x| {
                x.mul(min(x.add(three).max(V::zero()), six)).mul(sixth)
            }),
            Act::Gelu => each(arena, v, gelu),
            Act::HardSigmoid => each(arena, v, |x| hard_sigmoid(x, 1.0 / 6.0)),
            Act::SteepSigmoid => each(arena, v, |x| hard_sigmoid(x, 0.2)),
        }
    }
}

/// `f` of every value, in place; the last few of a row go through it padded.
///
/// # Safety
/// `arena` holds the view.
#[inline(always)]
unsafe fn each(arena: SyncPtr, v: &View, f: impl Fn(V) -> V) {
    let n = v.w * v.c;
    for y in 0..v.h {
        // SAFETY: row y of the view is n floats.
        unsafe {
            let p = arena.get().add(v.at(y as isize, 0));
            let mut k = 0;
            while k + 4 <= n {
                f(V::load(p.add(k))).store(p.add(k));
                k += 4;
            }
            if k < n {
                let mut t = [0f32; 4];
                core::ptr::copy_nonoverlapping(p.add(k), t.as_mut_ptr(), n - k);
                f(V::load(t.as_ptr())).store(t.as_mut_ptr());
                core::ptr::copy_nonoverlapping(t.as_ptr(), p.add(k), n - k);
            }
        }
    }
}

/// Each pixel `by` times across and down.
///
/// # Safety
/// `arena` holds the views, `o` `by` times `a`'s size.
unsafe fn repeat(arena: SyncPtr, a: &View, o: &View, by: usize) {
    for y in 0..o.h {
        // SAFETY: pixel (y / by, x) of `a`; row y of `o`, or the row above it.
        unsafe {
            let to = arena.get().add(o.at(y as isize, 0));
            if y % by != 0 {
                let above = arena.get().add(o.at(y as isize - 1, 0));
                core::ptr::copy_nonoverlapping(above, to, o.w * o.c);
                continue;
            }
            for x in 0..a.w {
                let from = arena.get().add(a.at((y / by) as isize, x as isize));
                for k in 0..by {
                    core::ptr::copy_nonoverlapping(from, to.add((x * by + k) * a.c), a.c);
                }
            }
        }
    }
}

/// The mean of each `h` x `w` pixels, windows side by side.
///
/// # Safety
/// `arena` holds the views; `o` is `a` divided by `h` and `w`, rounded down.
unsafe fn pool_mean(arena: SyncPtr, a: &View, o: &View, h: usize, w: usize) {
    let part = 1.0 / (h * w) as f32;
    for y in 0..o.h {
        for x in 0..o.w {
            for c in 0..a.c {
                let mut sum = 0f32;
                for k in 0..h * w {
                    let (iy, ix) = (y * h + k / w, x * w + k % w);
                    // SAFETY: inside the view.
                    sum += unsafe { *arena.get().add(a.at(iy as isize, ix as isize) + c) };
                }
                // SAFETY: inside the view.
                unsafe { *arena.get().add(o.at(y as isize, x as isize) + c) = sum * part };
            }
        }
    }
}

/// The largest of each pixel and those right of it, below, and both.
///
/// # Safety
/// `arena` holds the views, of one size.
unsafe fn spread(arena: SyncPtr, a: &View, o: &View) {
    for y in 0..a.h {
        let y1 = (y + 1).min(a.h - 1);
        for x in 0..a.w {
            let x1 = (x + 1).min(a.w - 1);
            for c in 0..a.c {
                // SAFETY: inside the views.
                unsafe {
                    let at =
                        |y: usize, x: usize| *arena.get().add(a.at(y as isize, x as isize) + c);
                    let m = at(y, x).max(at(y, x1)).max(at(y1, x)).max(at(y1, x1));
                    *arena.get().add(o.at(y as isize, x as isize) + c) = m;
                }
            }
        }
    }
}

/// Below zero, times the channel's slope.
///
/// # Safety
/// `arena` holds the views, both of one size; `slopes` has a value a channel.
unsafe fn prelu(arena: SyncPtr, a: &View, o: &View, slopes: &[f32]) {
    let c = a.c;
    assert!(slopes.len() == c);
    for y in 0..a.h {
        for x in 0..a.w {
            // SAFETY: one pixel of `c` values in each view.
            unsafe {
                let pa = arena.get().add(a.at(y as isize, x as isize));
                let po = arena.get().add(o.at(y as isize, x as isize));
                let mut k = 0;
                while k + 4 <= c {
                    let v = V::load(pa.add(k));
                    let s = V::load(slopes.as_ptr().add(k));
                    let r = v.max(V::zero()).madd(min(v, V::zero()), s);
                    r.store(po.add(k));
                    k += 4;
                }
                while k < c {
                    let v = *pa.add(k);
                    *po.add(k) = v.max(0.0) + v.min(0.0) * slopes[k];
                    k += 1;
                }
            }
        }
    }
}

/// Copies `a` and puts zeros in the channels after its own.
///
/// # Safety
/// `arena` holds the views; `o` is `a`'s size with as many channels or more.
unsafe fn widen(arena: SyncPtr, a: &View, o: &View) {
    for y in 0..a.h {
        for x in 0..a.w {
            // SAFETY: `a.c` values in one view, `o.c` in the other.
            unsafe {
                let po = arena.get().add(o.at(y as isize, x as isize));
                let pa = arena.get().add(a.at(y as isize, x as isize));
                core::ptr::copy_nonoverlapping(pa, po, a.c);
                core::ptr::write_bytes(po.add(a.c), 0, o.c - a.c);
            }
        }
    }
}

/// Transposed convolution, 2 x 2 with stride 2: each pixel becomes four,
/// each a dot product of its channels.
///
/// # Safety
/// `arena` holds the views, `o` twice `a`'s size; `p` is the bias, then for
/// each tap and channel out a weight per channel in.
unsafe fn double(arena: SyncPtr, a: &View, o: &View, p: &[f32]) {
    let (cin, cout) = (a.c, o.c);
    assert!(p.len() == cout * (1 + 4 * cin));
    for y in 0..o.h {
        for x in 0..o.w {
            // SAFETY: pixel (y / 2, x / 2) of `a`, pixel (y, x) of `o`, and
            // weights whose number was checked above.
            unsafe {
                let pa = arena.get().add(a.at((y / 2) as isize, (x / 2) as isize));
                let po = arena.get().add(o.at(y as isize, x as isize));
                let tap = (y % 2) * 2 + x % 2;
                for co in 0..cout {
                    let w = p.as_ptr().add(cout + (tap * cout + co) * cin);
                    let mut acc = V::zero();
                    let mut k = 0;
                    while k + 4 <= cin {
                        acc = acc.madd(V::load(pa.add(k)), V::load(w.add(k)));
                        k += 4;
                    }
                    let mut s = p[co] + acc.sum();
                    while k < cin {
                        s += *pa.add(k) * *w.add(k);
                        k += 1;
                    }
                    *po.add(co) = s;
                }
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
        let iy = (y * win.down) as isize - win.top as isize;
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
    // A few channels at a time, so each pass runs along the memory.
    const N: usize = 16;
    let mut c = 0;
    while c < a.c {
        let n = N.min(a.c - c);
        let mut sum = [0f64; N];
        for y in 0..a.h {
            for x in 0..a.w {
                // SAFETY: inside the view.
                let p = unsafe { arena.get().add(a.at(y as isize, x as isize) + c) };
                for (k, s) in sum[..n].iter_mut().enumerate() {
                    // SAFETY: as above, `c + k` being below `a.c`.
                    *s += unsafe { *p.add(k) } as f64;
                }
            }
        }
        for (k, s) in sum[..n].iter().enumerate() {
            // SAFETY: inside the view.
            unsafe { *arena.get().add(o.at(0, 0) + c + k) = (s / (a.h * a.w) as f64) as f32 };
        }
        c += n;
    }
}
