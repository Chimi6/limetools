//! Where every tensor lives in one arena: the zero border each needs for
//! the convolutions that read it, and an offset clear of every tensor alive
//! at the same time.

use crate::Error;
use crate::format::{Net, Op};
use matte::plan::View;

/// The most working memory a network may take, in floats (192 MB).
pub const MAX_ARENA: u64 = 48 << 20;

pub struct Plan {
    /// One per tensor.
    pub views: Vec<View>,
    /// Floats in all.
    pub len: usize,
}

impl Plan {
    pub fn new(net: &Net) -> Result<Plan, Error> {
        let n = net.shapes.len();
        let mut pad = vec![0usize; n];
        let (mut first, mut last) = (vec![0usize; n], vec![0usize; n]);
        for (i, op) in net.ops.iter().enumerate() {
            let (ins, k) = op.inputs();
            // Tensor t is made by op t - 1, and alive while op i reads it.
            // The input is alive from the start.
            (first[i + 1], last[i + 1]) = (i + 1, i + 1);
            for &t in &ins[..k] {
                last[t] = last[t].max(i + 1);
            }
            if let Op::Conv { a, win, .. } | Op::Depthwise { a, win, .. } = *op {
                let (s, o) = (net.shapes[a], net.shapes[i + 1]);
                // The last window's end, past the start of the picture.
                let far = |out: usize, inn: usize, before: usize, stride: usize| {
                    ((out - 1) * stride + win.k).saturating_sub(inn + before)
                };
                let need = win
                    .top
                    .max(win.left)
                    .max(far(o.h, s.h, win.top, win.down))
                    .max(far(o.w, s.w, win.left, win.stride));
                pad[a] = pad[a].max(need);
            }
        }
        for &t in &net.outputs {
            last[t] = usize::MAX;
        }
        let size = |t: usize| -> u64 {
            let (s, p) = (net.shapes[t], 2 * pad[t] as u64);
            ((s.h as u64 + p) * (s.w as u64 + p) * s.c as u64).div_ceil(4) * 4
        };
        // Largest first, each at the lowest offset clear of what is placed.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&t| (core::cmp::Reverse(size(t)), t));
        let mut at = vec![0u64; n];
        let mut placed: Vec<usize> = Vec::with_capacity(n);
        let mut len = 0u64;
        for &t in &order {
            let mut taken: Vec<(u64, u64)> = placed
                .iter()
                .filter(|&&u| first[u] <= last[t] && first[t] <= last[u])
                .map(|&u| (at[u], at[u] + size(u)))
                .collect();
            taken.sort_unstable();
            for (s, e) in taken {
                if at[t] + size(t) <= s {
                    break;
                }
                at[t] = at[t].max(e);
            }
            len = len.max(at[t] + size(t));
            if len > MAX_ARENA {
                return Err(Error::OutOfMemory);
            }
            placed.push(t);
        }
        let views = (0..n)
            .map(|t| View {
                off: at[t] as usize,
                h: net.shapes[t].h,
                w: net.shapes[t].w,
                c: net.shapes[t].c,
                pad: pad[t],
            })
            .collect();
        Ok(Plan {
            views,
            len: len as usize,
        })
    }
}
