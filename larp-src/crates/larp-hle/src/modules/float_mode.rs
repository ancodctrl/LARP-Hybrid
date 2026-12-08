//! Floating-point mode for console title threads and the XMA worker.
//! Port of larpcity/larp #1955 (HolyRoses, DavidDsz, LionelDerBoven).

/// MXCSR's flush-to-zero (results) and denormals-are-zero (inputs) bits.
pub(crate) const FTZ_DAZ: u32 = 0x8000 | 0x0040;

fn keeps_denormals(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("keep"))
}

/// On unless LARP_DENORMALS=keep, evaluated once per process.
pub(crate) fn flush_denormals() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var("LARP_DENORMALS").ok();
        let keep = keeps_denormals(value.as_deref());
        tracing::info!(flush = !keep,
            "title threads: denormal floats flushed to zero as on the console (LARP_DENORMALS=keep turns it off)");
        !keep
    })
}

/// Enables FTZ/DAZ without changing other MXCSR bits; non-x86-64 is unchanged.
pub fn console_float_mode() {
    if !flush_denormals() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut csr = 0u32;
        // SAFETY: only this thread's SSE control word; preserve all other bits.
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack));
            csr |= FTZ_DAZ;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr, options(nostack));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn denormals_are_flushed_unless_explicitly_kept() {
        assert!(!super::keeps_denormals(None));
        assert!(!super::keeps_denormals(Some("")));
        assert!(!super::keeps_denormals(Some("0")));
        assert!(super::keeps_denormals(Some("keep")));
        assert!(super::keeps_denormals(Some(" KEEP ")));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn float_mode_changes_only_ftz_daz_and_respects_opt_out() {
        unsafe fn read() -> u32 {
            let mut value = 0u32;
            unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut value, options(nostack)) };
            value
        }
        unsafe fn write(value: u32) {
            unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const value, options(nostack)) };
        }
        struct Restore(u32);
        impl Drop for Restore {
            fn drop(&mut self) { unsafe { write(self.0) }; }
        }
        let saved = Restore(unsafe { read() });
        let before = saved.0 & !super::FTZ_DAZ;
        unsafe { write(before) };
        super::console_float_mode();
        let after = unsafe { read() };
        let expected = if super::flush_denormals() { before | super::FTZ_DAZ } else { before };
        assert_eq!(after, expected);
    }
}
