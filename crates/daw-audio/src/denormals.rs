//! Turns on flush-to-zero around audio work.
#![expect(unsafe_code, reason = "no_denormals changes the FP control register")]

/// Runs `work` with denormal floating-point numbers flushed to zero, so a filter decaying
/// into silence cannot slow the audio thread down. The previous CPU setting comes back when
/// `work` returns.
pub(crate) fn without_denormals<T>(work: impl FnOnce() -> T) -> T {
    // SAFETY: `no_denormals` is unsafe because changing the FP control register is outside
    // what Rust's rules allow. `work` is only our own mixing and DSP code on f32 and f64,
    // which never relies on denormal arithmetic or on the rounding mode, and the register is
    // restored by a drop guard before this function returns.
    unsafe { no_denormals::no_denormals(work) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    #[test]
    fn denormals_are_flushed_inside_and_kept_outside() {
        let denormal = black_box(f32::MIN_POSITIVE / 4.0);

        let inside = without_denormals(|| black_box(denormal) * black_box(1.0));
        let outside = black_box(denormal) * black_box(1.0);

        assert_eq!(inside, 0.0);
        assert!(outside > 0.0, "the setting was not restored");
    }
}
