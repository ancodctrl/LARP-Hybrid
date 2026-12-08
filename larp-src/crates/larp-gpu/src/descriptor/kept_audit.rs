//! Read-only diagnostic for the retention problem addressed by #905.
//! The donor's generation snapshot and staged-list serial are not a proof
//! that a directly indexed title slot can be rewritten. Never change a
//! descriptor, release a resource, or advance a retirement clock here.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SLOTS_PER_TICK: u32 = 8192;
const PROBES_PER_TICK: u32 = 128;
const TICK_TIME: Duration = Duration::from_millis(1);
const REPORT_MS: u64 = 30_000;

fn enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

pub(super) fn table_key(made: u64) -> Option<(usize, u32)> {
    let generation = (made >> 32) as u32;
    (generation != 0 && generation >> super::KIND_SHIFT == 0)
        .then_some((made as u32 as usize, generation))
}

/// Compare with the *current* table entry under the table lock, never with
/// a snapshot from before the slot was made. Missing entries are not proof.
pub(super) fn invalidated(made: u64, current: Option<u32>) -> bool {
    table_key(made).is_some_and(|(_, generation)| {
        current.is_some_and(|now| now != 0 && now != generation)
    })
}

pub(super) enum Sample {
    Skip,
    Busy,
    Checked,
    PinnedBuffer(u64),
}

#[derive(Default)]
struct Window {
    slots: u64,
    probes: u64,
    busy: u64,
    candidates: u64,
    // Slot-weighted resource widths, NOT allocation sizes or reclaimable VRAM.
    // Multiple slots can refer to the same resource; repeated samples count again.
    slot_width_bytes: u64,
    max_tick_us: u64,
}

impl Window {
    /// Returns whether the expensive-probe allowance should be charged.
    fn add(&mut self, sample: Sample) -> bool {
        self.slots = self.slots.saturating_add(1);
        match sample {
            Sample::Skip => return false,
            Sample::Busy => self.busy = self.busy.saturating_add(1),
            Sample::Checked => (),
            Sample::PinnedBuffer(width) => {
                self.candidates = self.candidates.saturating_add(1);
                self.slot_width_bytes = self.slot_width_bytes.saturating_add(width);
            }
        }
        self.probes = self.probes.saturating_add(1);
        true
    }
}

#[derive(Default)]
struct Cursor {
    heap: usize,
    slot: u32,
}

impl Cursor {
    fn next_heap(&mut self, heaps: usize) {
        self.heap = if heaps == 0 || self.heap >= heaps - 1 { 0 } else { self.heap + 1 };
        self.slot = 0;
    }

    fn fit(&mut self, heaps: usize) {
        if self.heap >= heaps {
            self.heap = 0;
            self.slot = 0;
        }
    }
}

#[derive(Default)]
struct State {
    cursor: Cursor,
    window: Window,
    last_report: u64,
}

/// Called from the existing once-a-second host sweep. Off by default.
/// Never waits for the heap registry, slot stripes, view table or kept locks.
/// Bounded rotating samples rather than a full heap traversal at submit time.
pub(crate) fn sweep() {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| {
        let on = enabled(std::env::var("LARP_KEPT_AUDIT").ok().as_deref());
        if on {
            tracing::info!("kept audit: read-only samples of invalidated buffer-view records; no reclamation");
        }
        on
    }) {
        return;
    }
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    let Ok(mut state) = STATE.get_or_init(Default::default).try_lock() else { return };
    let Ok(heaps) = super::SHADER_HEAPS.try_read() else { return };
    let started = Instant::now();
    state.cursor.fit(heaps.len());
    let mut slots = 0;
    let mut probes = 0;
    let mut visited = 0;
    while visited < heaps.len() && slots < SLOTS_PER_TICK && probes < PROBES_PER_TICK && started.elapsed() < TICK_TIME {
        let (_, _, at) = heaps[state.cursor.heap];
        // SAFETY: the registry's read lock excludes removal and destruction
        // of this registered heap. No pointer escapes the lock.
        let heap = unsafe { &*(at as *const super::Heap) };
        if !heap.samplers()
            && let Some(Some(host)) = heap.host.get()
            && state.cursor.slot < host.count()
        {
            let index = state.cursor.slot;
            state.cursor.slot += 1;
            slots += 1;
            probes += u32::from(state.window.add(host.audit_kept_slot(index)));
            if state.cursor.slot < host.count() {
                continue;
            }
        }
        visited += 1;
        state.cursor.next_heap(heaps.len());
    }
    drop(heaps);
    let micros = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
    state.window.max_tick_us = state.window.max_tick_us.max(micros);
    let now = crate::host::now_ms();
    if now.saturating_sub(state.last_report) >= REPORT_MS {
        let w = std::mem::take(&mut state.window);
        state.last_report = now;
        tracing::info!(
            slots = w.slots,
            probes = w.probes,
            busy = w.busy,
            candidate_samples = w.candidates,
            slot_width_mib = w.slot_width_bytes as f64 / 1048576.0,
            max_tick_us = w.max_tick_us,
            "kept audit: sampled invalidated explicit buffer views (repeated/aliased samples count again; not reclaimable VRAM)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(index: u32, generation: u32) -> u64 {
        u64::from(generation) << 32 | u64::from(index)
    }

    #[test]
    fn audit_only_accepts_explicit_enable() {
        for v in [None, Some(""), Some("0"), Some("off"), Some("garbage")] {
            assert!(!enabled(v));
        }
        for v in ["1", "on", " true "] { assert!(enabled(Some(v))); }
    }

    #[test]
    fn audit_rejects_empty_inline_and_missing_entries() {
        for made in [0, u64::from(u32::MAX), key(0, 1 << super::super::KIND_SHIFT),
            key(0, 2 << super::super::KIND_SHIFT), key(0, 3 << super::super::KIND_SHIFT)] {
            assert_eq!(table_key(made), None);
            assert!(!invalidated(made, Some(2)));
        }
        assert!(!invalidated(key(1, 3), None));
        assert!(!invalidated(key(1, 3), Some(0)));
        assert_eq!(table_key(key(3, 4)), Some((3, 4)));
    }

    #[test]
    fn audit_uses_current_generation_including_reuse_and_wrap() {
        let old = key(7, 4);
        let new = key(7, 5);
        assert!(invalidated(old, Some(5)));
        assert!(!invalidated(new, Some(5)));
        assert!(invalidated(key(7, super::super::GENERATIONS), Some(1)));
        assert!(!invalidated(key(7, 1), Some(1)));
    }

    #[test]
    fn audit_counts_only_probes_and_saturates_width() {
        let mut w = Window::default();
        assert!(!w.add(Sample::Skip));
        assert!(w.add(Sample::Busy));
        assert!(w.add(Sample::Checked));
        assert!(w.add(Sample::PinnedBuffer(u64::MAX)));
        assert!(w.add(Sample::PinnedBuffer(100)));
        assert_eq!((w.slots, w.probes, w.busy, w.candidates, w.slot_width_bytes), (5, 4, 1, 2, u64::MAX));
    }

    #[test]
    fn audit_cursor_wraps_and_handles_registry_shrink() {
        let mut c = Cursor { heap: 1, slot: 9 };
        c.next_heap(3);
        assert_eq!((c.heap, c.slot), (2, 0));
        c.next_heap(3);
        assert_eq!((c.heap, c.slot), (0, 0));
        c.heap = 5;
        c.slot = 100;
        c.fit(1);
        assert_eq!((c.heap, c.slot), (0, 0));
        c.next_heap(0);
        assert_eq!((c.heap, c.slot), (0, 0));
    }
}
