//! Hybrid port of DelusionFix v1.7.0 (0f3a23cdb69be5a5bac77d764757335c4bf4b627),
//! retaining the exact empty-byte predicate and opt-in of the donor.
//! `LARP_TINT_FIX=1` (off by default; larpcity/larp #553 by dot-mike): the
//! title's per-object lookup in the frame's instance map (`title+0x50EB750`,
//! the view finish job's fill of one item) gives up on a key the map does not
//! hold, instead of probing for it for ever.
//!
//! **The freeze.** The lookup hashes the object's key and probes the map's
//! groups of 16 control bytes (then 16 slots of 8 bytes): a tag match whose
//! slot holds the key ends it; no match steps to the next group
//! (`+0x50EB9D1`: `inc eax; jmp +0x50EB80F`) with no test for an empty slot
//! and no bound. A key the map lacks (an object still in a view's list after
//! its entry went, as when the house repairs task completes) keeps the render
//! worker turning; no frame begins again.
//!
//! **The fix.** The step jumps to `int3` padding at `+0x55E824D`, which tests
//! the current group for an empty slot and, if there is one, returns through
//! the function's own exit (`+0x50EB910`); otherwise it steps on as the stock
//! bytes did. The object then draws nothing for this view and frame, as the
//! title does for an item without its bin.
//!
//! **Empty, and only empty.** #553 took any control byte with its top bit set
//! as empty (`vpmovmskb` of the group). Swiss-style maps also mark a deleted
//! slot (0xFE) with the top bit; a probe must step over those, or a key held
//! in a later group is missed. This map is rebuilt every frame and its entries
//! are only inserted or cleared all at once (`heap_events/view_guard.rs`;
//! #553's own reading), so it should hold no deleted marks, but the test here
//! is exact either way at no cost in size: the group is loaded with `vpabsb`
//! (each byte's signed absolute value) instead of `vmovdqu`, and only 0x80
//! (-128, whose absolute value is itself) keeps its top bit: 0xFE and 0xFF
//! become 2 and 1, full slots (0x00-0x7F) stay below 0x80.
//!
//! Registers: `r11` and `xmm1` as #553 (the probe's scratch there); nothing
//! else is written. Both sites are preflighted before any write; if the jump
//! fails, the cave is restored. This is not a general bound on the probe: a
//! completely full map with a missing key can still loop as in the title.

/// The build these places are for.
const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The probe's step to the next group, its stock bytes (`inc eax; jmp LOOP`).
const STEP: usize = 0x050E_B9D1;
const STOCK_STEP: [u8; 7] = [0xFF, 0xC0, 0xE9, 0x37, 0xFE, 0xFF, 0xFF];
/// `int3` padding the test goes in.
const CAVE: usize = 0x055E_824D;
/// The function's exit, and the probe's loop head.
const EXIT: usize = 0x050E_B910;
const LOOP: usize = 0x050E_B80F;

/// `rel32` of a jump that ends at `from_end` and lands on `to`.
fn rel(from_end: usize, to: usize) -> [u8; 4] {
    ((to as i64 - from_end as i64) as i32).to_le_bytes()
}

/// The cave's code: the current group's empty slots (control byte 0x80 alone)
/// end the lookup through [`EXIT`]; none, and it steps to the next group.
fn cave_code() -> Vec<u8> {
    let mut cave = vec![
        0x4C, 0x8D, 0x1C, 0xC0, // lea r11, [rax + rax*8]
        0x49, 0xC1, 0xE3, 0x04, // shl r11, 4: the group's offset (0x90 bytes a group)
        0xC4, 0xA2, 0x79, 0x1C, 0x0C, 0x1A, // vpabsb xmm1, [rdx + r11]: top bit left on 0x80 alone
        0xC5, 0x79, 0xD7, 0xD9, // vpmovmskb r11d, xmm1: one bit per empty slot
        0x45, 0x85, 0xDB, // test r11d, r11d
        0x0F, 0x85, // jne EXIT
    ];
    cave.extend(rel(CAVE + cave.len() + 4, EXIT));
    cave.extend([0xFF, 0xC0, 0xE9]); // inc eax; jmp LOOP
    cave.extend(rel(CAVE + cave.len() + 4, LOOP));
    cave
}

/// The step's new bytes: a jump into the cave, two `nop`s after it.
fn step_code() -> Vec<u8> {
    let mut step = vec![0xE9];
    step.extend(rel(STEP + 5, CAVE));
    step.extend([0x90, 0x90]);
    step
}

fn enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

fn code_span(info: &larp_pe::ImageInfo, rva: usize, len: usize) -> bool {
    let Some(end) = rva.checked_add(len) else { return false };
    end <= info.size_of_image as usize && info.sections.iter().any(|s| {
        let start = s.rva as usize;
        rva >= start && start.checked_add(s.virtual_size as usize).is_some_and(|limit| end <= limit)
            && s.characteristics & 0x6000_0000 == 0x6000_0000
    })
}

fn preflight(info: &larp_pe::ImageInfo, mut matches: impl FnMut(usize, &[u8]) -> bool) -> bool {
    let padding = vec![0xCC; cave_code().len()];
    code_span(info, STEP, STOCK_STEP.len()) && code_span(info, CAVE, padding.len())
        && code_span(info, EXIT, 1) && code_span(info, LOOP, 1)
        && matches(STEP, &STOCK_STEP) && matches(CAVE, &padding)
}

/// A failed individual patch leaves its bytes unchanged (loader::patch contract).
/// If rollback itself fails, propagate the error so run() refuses title startup.
fn apply(mut patch: impl FnMut(usize, &[u8], &[u8]) -> anyhow::Result<()>) -> anyhow::Result<bool> {
    let cave = cave_code();
    let padding = vec![0xCC; cave.len()];
    if let Err(e) = patch(CAVE, &padding, &cave) {
        tracing::warn!(error = %e, "tint fix: cave not placed");
        return Ok(false);
    }
    if let Err(e) = patch(STEP, &STOCK_STEP, &step_code()) {
        patch(CAVE, &cave, &padding)
            .map_err(|rollback| anyhow::anyhow!("tint fix: step failed ({e}); rollback failed ({rollback}); refusing title start"))?;
        tracing::warn!(error = %e, "tint fix: step not placed; cave restored");
        return Ok(false);
    }
    Ok(true)
}

/// Before any title thread runs; keep the donor's explicit opt-in.
pub fn install(blake3_hex: &str, image: &larp_loader::LoadedImage) -> anyhow::Result<()> {
    if !enabled(std::env::var("LARP_TINT_FIX").ok().as_deref()) { return Ok(()); }
    if blake3_hex != KNOWN_BLAKE3 {
        tracing::warn!("tint fix: unsupported title; not placed");
        return Ok(());
    }
    // The VEX-encoded byte instructions require AVX (including OS support).
    if !std::is_x86_feature_detected!("avx") || !std::is_x86_feature_detected!("ssse3") {
        tracing::warn!("tint fix: host lacks AVX/SSSE3; not placed");
        return Ok(());
    }
    let base = image.base();
    if !preflight(image.info(), |rva, old| {
        // SAFETY: preflight only calls this for checked executable spans in the mapped image.
        unsafe { std::slice::from_raw_parts((base + rva) as *const u8, old.len()) == old }
    }) {
        tracing::warn!("tint fix: signature mismatch; no bytes changed");
        return Ok(());
    }
    if apply(|rva, old, new| {
        // SAFETY: checked stock bytes, same-length replacement, before title execution.
        unsafe { larp_loader::patch(base + rva, old, new) }.map_err(Into::into)
    })? {
        tracing::info!("hook: instance map lookup stops at an empty group (LARP_TINT_FIX)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the cave's `vpabsb` leaves of a control byte's top bit.
    fn empty_bit(c: u8) -> bool {
        (c as i8).wrapping_abs() as u8 & 0x80 != 0
    }

    /// The patched probe over `groups` (16 control bytes and 16 keys each), as
    /// the title runs it with the fix: a tag match holding `key` finds it; a
    /// group with an empty slot and no match ends it (`None`); else the next
    /// group. `limit` stands for the title's loop never ending.
    fn probe(groups: &[([u8; 16], [u32; 16])], tag: u8, key: u32, first: usize, limit: usize) -> Result<Option<(usize, usize)>, ()> {
        for g in (first..).take(limit) {
            let (ctrl, keys) = &groups[g % groups.len()];
            if let Some(i) = (0..16).find(|&i| ctrl[i] == tag && keys[i] == key) {
                return Ok(Some((g % groups.len(), i)));
            }
            if ctrl.iter().any(|&c| empty_bit(c)) {
                return Ok(None);
            }
        }
        Err(())
    }

    #[test]
    fn only_0x80_reads_as_empty() {
        for c in 0..=255u8 {
            assert_eq!(empty_bit(c), c == 0x80, "{c:#x}");
        }
    }

    #[test]
    fn a_held_key_past_a_deleted_mark_is_found_and_a_missing_one_ends() {
        let full = |tag: u8, key: u32| ([tag; 16], [key; 16]);
        let mut deleted = full(0x11, 1);
        deleted.0[3] = 0xFE; // a deleted mark in the first group
        let mut target = full(0x22, 7);
        target.1[5] = 42;
        target.0[5] = 0x33;
        let mut with_empty = full(0x11, 1);
        with_empty.0[9] = 0x80;
        let groups = [deleted, target, with_empty];
        // Held: found in the second group, past the deleted mark (#553's test
        // of the top bit would have ended in the first group).
        assert_eq!(probe(&groups, 0x33, 42, 0, 64), Ok(Some((1, 5))));
        // Missing: ends at the third group's empty slot.
        assert_eq!(probe(&groups, 0x33, 43, 0, 64), Ok(None));
        // A map with no empty slot at all still loops as the title does.
        assert_eq!(probe(&groups[..2], 0x33, 43, 0, 64), Err(()));
    }

    #[test]
    fn the_jumps_land_where_they_should() {
        let cave = cave_code();
        assert_eq!(cave.len(), 34, "fits the padding #553 measured");
        let at = |i: usize| i32::from_le_bytes(cave[i..i + 4].try_into().unwrap()) as i64;
        // jne rel32 at 23..27, jmp rel32 at 30..34.
        assert_eq!(CAVE as i64 + 27 + at(23), EXIT as i64);
        assert_eq!(CAVE as i64 + 34 + at(30), LOOP as i64);
        let step = step_code();
        assert_eq!(step.len(), STOCK_STEP.len());
        let to = i32::from_le_bytes(step[1..5].try_into().unwrap()) as i64;
        assert_eq!(STEP as i64 + 5 + to, CAVE as i64);
        // The stock step's own jump goes to LOOP.
        let stock = i32::from_le_bytes(STOCK_STEP[3..7].try_into().unwrap()) as i64;
        assert_eq!(STEP as i64 + 7 + stock, LOOP as i64);
    }

    #[test]
    fn tint_opt_in_matches_donor() {
        for value in [None, Some(""), Some("0"), Some("off"), Some("false"), Some("yes")] {
            assert!(!enabled(value));
        }
        for value in ["1", "on", "true", " 1 "] { assert!(enabled(Some(value))); }
    }

    #[test]
    fn tint_transaction_restores_cave_on_failed_step() {
        for fail in [None, Some(0), Some(1)] {
            let mut sites = [vec![0xCC; cave_code().len()], STOCK_STEP.to_vec()];
            let original = sites.clone();
            let mut calls = 0;
            let applied = apply(|rva, old, new| {
                let i = if rva == CAVE { 0 } else { assert_eq!(rva, STEP); 1 };
                let call = calls;
                calls += 1;
                assert_eq!(sites[i].as_slice(), old);
                if fail == Some(call) { anyhow::bail!("simulated failure"); }
                sites[i].copy_from_slice(new);
                Ok(())
            }).unwrap();
            if fail.is_some() {
                assert!(!applied);
                assert_eq!(sites, original);
            } else {
                assert!(applied);
                assert_eq!(sites, [cave_code(), step_code()]);
            }
        }
        let result = apply(|rva, old, _| {
            if rva == STEP || old == cave_code().as_slice() { anyhow::bail!("simulated failure"); }
            Ok(())
        });
        assert!(result.is_err());
    }

    #[test]
    #[ignore = "requires the locally owned original title executable; read only"]
    fn tint_actual_title_preflight() {
        let bytes = std::fs::read(std::env::var_os("HYBRID_TINT_TEST_EXE").expect("original title path")).unwrap();
        let hash = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(hash, KNOWN_BLAKE3);
        let info = larp_pe::ImageInfo::parse(&bytes).unwrap();
        let raw_matches = |rva: usize, old: &[u8]| {
            info.sections.iter().any(|s| {
                let Some(delta) = rva.checked_sub(s.rva as usize) else { return false };
                if !delta.checked_add(old.len()).is_some_and(|end| end <= s.file_size as usize) { return false; }
                let Some(offset) = (s.file_offset as usize).checked_add(delta) else { return false };
                offset.checked_add(old.len()).and_then(|end| bytes.get(offset..end)) == Some(old)
            })
        };
        assert!(preflight(&info, raw_matches));
        assert!(!preflight(&info, |rva, old| rva != CAVE && raw_matches(rva, old)));
        assert!(!preflight(&info, |rva, old| rva != STEP && raw_matches(rva, old)));
        println!("TINT_TITLE_PREFLIGHT: {hash}; both original signatures and branch destinations verified");
    }

}
