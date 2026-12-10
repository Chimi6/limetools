//! One sort for the whole crate: a stable LSD radix sort of `u64`s on their
//! high 32 bits (the key; the low 32 are a payload, usually an index).
//! Linear time, and a few hundred bytes of WebAssembly where each use of
//! the standard library's generic sorts added 5 to 10 KB.

use alloc::vec;
use alloc::vec::Vec;

/// An order-preserving `u32` for an `f32` (negatives included; NaN last).
#[inline(always)]
pub fn f32_key(x: f32) -> u32 {
    let b = x.to_bits();
    if b & 0x8000_0000 != 0 {
        !b
    } else {
        b | 0x8000_0000
    }
}

/// `key << 32 | payload`.
#[inline(always)]
pub fn pack(key: u32, payload: u32) -> u64 {
    (key as u64) << 32 | payload as u64
}

/// Sorts by the high 32 bits, stably (equal keys keep their order).
pub fn sort(v: &mut [u64]) {
    if v.len() < 2 {
        return;
    }
    if v.len() <= 32 {
        // Insertion sort: stable, and cheaper than four passes here.
        for i in 1..v.len() {
            let x = v[i];
            let mut j = i;
            while j > 0 && (v[j - 1] >> 32) > (x >> 32) {
                v[j] = v[j - 1];
                j -= 1;
            }
            v[j] = x;
        }
        return;
    }
    let mut tmp = vec![0u64; v.len()];
    let mut src_is_v = true;
    for pass in 0..4 {
        let shift = 32 + pass * 8;
        let (src, dst): (&[u64], &mut [u64]) = if src_is_v {
            (&*v, &mut tmp[..])
        } else {
            (&tmp[..], &mut *v)
        };
        let mut count = [0usize; 256];
        for &x in src {
            count[((x >> shift) & 255) as usize] += 1;
        }
        // Skip a pass where every key has the same byte.
        if count.contains(&src.len()) {
            continue;
        }
        let mut sum = 0;
        for c in count.iter_mut() {
            let n = *c;
            *c = sum;
            sum += n;
        }
        for &x in src {
            let b = ((x >> shift) & 255) as usize;
            dst[count[b]] = x;
            count[b] += 1;
        }
        src_is_v = !src_is_v;
    }
    if !src_is_v {
        v.copy_from_slice(&tmp);
    }
}

/// Sorts `items` by `key`, stably, through the radix sort.
pub fn sort_by_key<T: Copy>(items: &mut [T], key: impl Fn(&T) -> u32) {
    let mut order: Vec<u64> = items
        .iter()
        .enumerate()
        .map(|(i, t)| pack(key(t), i as u32))
        .collect();
    sort(&mut order);
    let sorted: Vec<T> = order.iter().map(|&o| items[o as u32 as usize]).collect();
    items.copy_from_slice(&sorted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_like_std_and_is_stable() {
        let mut seed = 5u32;
        for n in [0usize, 1, 2, 31, 33, 1000, 50_000] {
            let mut v: Vec<u64> = (0..n as u32)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    pack(seed % 997, i)
                })
                .collect();
            let mut want = v.clone();
            want.sort_by_key(|x| x >> 32); // stable
            sort(&mut v);
            assert_eq!(v, want);
        }
        let mut f = vec![3.5f32, -1.0, 0.0, -0.0, 1e-30, -7.25, 100.0];
        sort_by_key(&mut f, |x| f32_key(*x));
        assert_eq!(f, [-7.25, -1.0, -0.0, 0.0, 1e-30, 3.5, 100.0]);
    }
}
