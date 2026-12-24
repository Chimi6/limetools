//! Four float32 lanes: WebAssembly SIMD128 when built with `+simd128`,
//! SSE on x86-64 (so native tests and benchmarks run the same kernels with
//! the same rounding), and plain arrays elsewhere. Multiply and add are
//! separate (no fused multiply-add), as in baseline SIMD128, so every
//! backend computes bit-identical results.
//!
//! Loads and stores take raw pointers: the kernels compute addresses from
//! the tensor plan, which `plan.rs` sizes so that every access is in bounds.
#![allow(unsafe_code)]
#![allow(clippy::should_implement_trait)]

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod imp {
    use core::arch::wasm32::*;

    #[derive(Clone, Copy)]
    pub struct V(v128);

    impl V {
        #[inline(always)]
        pub fn zero() -> V {
            V(f32x4_splat(0.0))
        }
        #[inline(always)]
        pub fn splat(x: f32) -> V {
            V(f32x4_splat(x))
        }
        /// # Safety
        /// `p` must be valid for reading 4 floats.
        #[inline(always)]
        pub unsafe fn load(p: *const f32) -> V {
            // SAFETY: the caller's contract; v128.load has no alignment requirement.
            V(unsafe { v128_load(p as *const v128) })
        }
        /// # Safety
        /// `p` must be valid for reading 1 float.
        #[inline(always)]
        pub unsafe fn load_splat(p: *const f32) -> V {
            // SAFETY: the caller's contract.
            V(unsafe { v128_load32_splat(p as *const u32) })
        }
        /// # Safety
        /// `p` must be valid for writing 4 floats.
        #[inline(always)]
        pub unsafe fn store(self, p: *mut f32) {
            // SAFETY: the caller's contract.
            unsafe { v128_store(p as *mut v128, self.0) }
        }
        #[inline(always)]
        pub fn add(self, o: V) -> V {
            V(f32x4_add(self.0, o.0))
        }
        #[inline(always)]
        pub fn sub(self, o: V) -> V {
            V(f32x4_sub(self.0, o.0))
        }
        #[inline(always)]
        pub fn mul(self, o: V) -> V {
            V(f32x4_mul(self.0, o.0))
        }
        #[inline(always)]
        pub fn div(self, o: V) -> V {
            V(f32x4_div(self.0, o.0))
        }
        /// `self + a * b`, rounded twice.
        #[inline(always)]
        pub fn madd(self, a: V, b: V) -> V {
            V(f32x4_add(self.0, f32x4_mul(a.0, b.0)))
        }
        /// Lane-wise `if self < o { o } else { self }`.
        #[inline(always)]
        pub fn max(self, o: V) -> V {
            V(f32x4_pmax(self.0, o.0))
        }
        #[inline(always)]
        pub fn sum(self) -> f32 {
            let a = f32x4_extract_lane::<0>(self.0) + f32x4_extract_lane::<1>(self.0);
            let b = f32x4_extract_lane::<2>(self.0) + f32x4_extract_lane::<3>(self.0);
            a + b
        }
    }
}

#[cfg(all(target_arch = "x86_64", not(target_feature = "simd128")))]
mod imp {
    use core::arch::x86_64::*;

    #[derive(Clone, Copy)]
    pub struct V(__m128);

    impl V {
        #[inline(always)]
        pub fn zero() -> V {
            // SAFETY: SSE is part of the x86-64 baseline.
            V(unsafe { _mm_setzero_ps() })
        }
        #[inline(always)]
        pub fn splat(x: f32) -> V {
            // SAFETY: SSE is baseline.
            V(unsafe { _mm_set1_ps(x) })
        }
        /// # Safety
        /// `p` must be valid for reading 4 floats.
        #[inline(always)]
        pub unsafe fn load(p: *const f32) -> V {
            // SAFETY: the caller's contract; unaligned load.
            V(unsafe { _mm_loadu_ps(p) })
        }
        /// # Safety
        /// `p` must be valid for reading 1 float.
        #[inline(always)]
        pub unsafe fn load_splat(p: *const f32) -> V {
            // SAFETY: the caller's contract.
            V(unsafe { _mm_set1_ps(*p) })
        }
        /// # Safety
        /// `p` must be valid for writing 4 floats.
        #[inline(always)]
        pub unsafe fn store(self, p: *mut f32) {
            // SAFETY: the caller's contract; unaligned store.
            unsafe { _mm_storeu_ps(p, self.0) }
        }
        #[inline(always)]
        pub fn add(self, o: V) -> V {
            // SAFETY: SSE is baseline.
            V(unsafe { _mm_add_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub fn sub(self, o: V) -> V {
            // SAFETY: SSE is baseline.
            V(unsafe { _mm_sub_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub fn mul(self, o: V) -> V {
            // SAFETY: SSE is baseline.
            V(unsafe { _mm_mul_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub fn div(self, o: V) -> V {
            // SAFETY: SSE is baseline.
            V(unsafe { _mm_div_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub fn madd(self, a: V, b: V) -> V {
            self.add(a.mul(b))
        }
        /// Lane-wise `if self < o { o } else { self }` (as wasm's pmax).
        #[inline(always)]
        pub fn max(self, o: V) -> V {
            // SAFETY: SSE is baseline. maxps(a, b) = a > b ? a : b, so
            // maxps(o, self) = o > self ? o : self.
            V(unsafe { _mm_max_ps(o.0, self.0) })
        }
        #[inline(always)]
        pub fn sum(self) -> f32 {
            let mut a = [0f32; 4];
            // SAFETY: `a` holds 4 floats.
            unsafe { _mm_storeu_ps(a.as_mut_ptr(), self.0) };
            (a[0] + a[1]) + (a[2] + a[3])
        }
    }
}

#[cfg(not(any(
    all(target_arch = "wasm32", target_feature = "simd128"),
    all(target_arch = "x86_64", not(target_feature = "simd128"))
)))]
mod imp {
    #[derive(Clone, Copy)]
    pub struct V([f32; 4]);

    impl V {
        #[inline(always)]
        pub fn zero() -> V {
            V([0.0; 4])
        }
        #[inline(always)]
        pub fn splat(x: f32) -> V {
            V([x; 4])
        }
        /// # Safety
        /// `p` must be valid for reading 4 floats.
        #[inline(always)]
        pub unsafe fn load(p: *const f32) -> V {
            // SAFETY: the caller's contract.
            V(unsafe { core::ptr::read_unaligned(p as *const [f32; 4]) })
        }
        /// # Safety
        /// `p` must be valid for reading 1 float.
        #[inline(always)]
        pub unsafe fn load_splat(p: *const f32) -> V {
            // SAFETY: the caller's contract.
            V([unsafe { *p }; 4])
        }
        /// # Safety
        /// `p` must be valid for writing 4 floats.
        #[inline(always)]
        pub unsafe fn store(self, p: *mut f32) {
            // SAFETY: the caller's contract.
            unsafe { core::ptr::write_unaligned(p as *mut [f32; 4], self.0) }
        }
        #[inline(always)]
        fn zip(self, o: V, f: impl Fn(f32, f32) -> f32) -> V {
            V([
                f(self.0[0], o.0[0]),
                f(self.0[1], o.0[1]),
                f(self.0[2], o.0[2]),
                f(self.0[3], o.0[3]),
            ])
        }
        #[inline(always)]
        pub fn add(self, o: V) -> V {
            self.zip(o, |a, b| a + b)
        }
        #[inline(always)]
        pub fn sub(self, o: V) -> V {
            self.zip(o, |a, b| a - b)
        }
        #[inline(always)]
        pub fn mul(self, o: V) -> V {
            self.zip(o, |a, b| a * b)
        }
        #[inline(always)]
        pub fn div(self, o: V) -> V {
            self.zip(o, |a, b| a / b)
        }
        #[inline(always)]
        pub fn madd(self, a: V, b: V) -> V {
            self.add(a.mul(b))
        }
        #[inline(always)]
        pub fn max(self, o: V) -> V {
            self.zip(o, |a, b| if a < b { b } else { a })
        }
        #[inline(always)]
        pub fn sum(self) -> f32 {
            (self.0[0] + self.0[1]) + (self.0[2] + self.0[3])
        }
    }
}

pub use imp::V;
