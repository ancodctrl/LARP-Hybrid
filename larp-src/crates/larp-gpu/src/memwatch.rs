//! Read-only memory watch adapted from DelusionFix v1.7.0 / larp-dilih.
//! Read-only unless LARP_MEM_WATCH=1 and LARP_MEM_PRESSURE_PCT=85..99.
//! Optional pressure ceiling uses the existing cardmem/mips limits, without
//! forced destruction, changes to the title's stream pool or allocator ABI.
//! The worker samples every minute; no new queries on the rendering thread.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::hostmem::{POOLS, Place};

const PERIOD: u64 = 60;
const SAMPLES: usize = 61;
const WINDOW: u64 = 1800;
const SETTLE: u64 = 600;
const WARN_MB_MIN: f64 = 20.0;
const MB: u64 = 1 << 20;
const CATS: usize = POOLS.len() + 2;

#[derive(Clone, Copy)]
struct Sample {
    at: u64,
    budget: u64,
    used: u64,
    shared: u64,
    private: u64,
    working: u64,
    commit: u64,
    limit: u64,
    cats: [u64; CATS],
}

fn pct(part: u64, whole: u64) -> u64 {
    if whole == 0 { 0 } else { ((part as u128 * 100 / whole as u128).min(u64::MAX as u128)) as u64 }
}

/// Least squares, MiB/min, including actual elapsed time between samples.
fn slope(points: &[(u64, u64)]) -> f64 {
    if points.len() < 2 { return 0.0; }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0 as f64).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1 as f64).sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for &(x, y) in points {
        let dx = x as f64 - mx;
        sxy += dx * (y as f64 - my);
        sxx += dx * dx;
    }
    if sxx == 0.0 { 0.0 } else { sxy / sxx * 60.0 / MB as f64 }
}

#[derive(Default)]
struct Latch(bool);

impl Latch {
    fn passes(&mut self, value: f64, limit: f64) -> bool {
        if self.0 {
            self.0 = value >= limit / 2.0;
            false
        } else {
            self.0 = value > limit;
            self.0
        }
    }
}

fn category(i: usize) -> &'static str {
    if i < POOLS.len() { POOLS[i].name() }
    else if i == POOLS.len() { "free in layer heaps" }
    else { "unaccounted local VRAM" }
}

fn read(at: u64) -> Option<Sample> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let [own, shared] = crate::host::host_if_initialized()?.video_memory_groups()?;
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: own process, correct structure size and output pointer.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) } == 0 {
        return None;
    }
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: sized structure; a failed sample is skipped rather than counted as zero.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { return None; }
    let a = crate::hostmem::now();
    let mut cats = [0; CATS];
    // Local VRAM only; shared memory is reported separately.
    for (cat, pool) in cats.iter_mut().zip(&a.pools) { *cat = pool[Place::Card as usize]; }
    cats[POOLS.len()] = a.free[Place::Card as usize];
    cats[POOLS.len() + 1] = own[1].saturating_sub(a.total(Place::Card));
    Some(Sample {
        at, budget: own[0], used: own[1], shared: shared[1],
        private: c.PrivateUsage as u64, working: c.WorkingSetSize as u64,
        commit: m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile),
        limit: m.ullTotalPageFile, cats,
    })
}

fn push(ring: &mut VecDeque<Sample>, s: Sample) {
    if ring.len() == SAMPLES { ring.pop_front(); }
    ring.push_back(s);
}

/// No warnings until the sample window covers 30 minutes after warm-up.
fn full_window(ring: &VecDeque<Sample>, now: u64) -> bool {
    now >= SETTLE + WINDOW &&
        ring.iter().any(|s| s.at >= SETTLE && s.at <= now.saturating_sub(WINDOW))
}

/// The optional cap is based on the real DXGI budget, not the effective
/// capped budget, to avoid feeding the cap back into its own threshold.
#[derive(Debug, Default)]
struct Pressure {
    threshold: Option<u64>,
    above: u8,
    below: u8,
    cap: u64,
}

impl Pressure {
    fn update(&mut self, sample: Option<(u64, u64)>) -> Option<u64> {
        let Some(threshold) = self.threshold else { return None };
        let Some((used, budget)) = sample.filter(|&(_, budget)| budget != 0) else {
            // Fail open immediately when the underlying budget is unknown.
            self.above = 0;
            self.below = 0;
            return (std::mem::take(&mut self.cap) != 0).then_some(0);
        };
        let ratio = pct(used, budget);
        if self.cap == 0 {
            self.above = if ratio >= threshold { self.above.saturating_add(1) } else { 0 };
            if self.above >= 2 {
                // One ceiling per pressure episode; no ratchet on subsequent
                // samples. The live system and launch ceilings remain in force.
                self.cap = used;
                self.above = 0;
                return Some(self.cap);
            }
        } else {
            self.below = if ratio <= threshold - 5 { self.below.saturating_add(1) } else { 0 };
            if self.below >= 2 {
                self.below = 0;
                self.cap = 0;
                return Some(0);
            }
        }
        None
    }
}

fn pressure_threshold(value: Option<&str>) -> Option<u64> {
    let value = value?.trim().parse::<u64>().ok()?;
    (85..=99).contains(&value).then_some(value)
}

fn run(threshold: Option<u64>) {
    let start = Instant::now();
    let mut pressure = Pressure { threshold, ..Pressure::default() };
    let mut ring = VecDeque::with_capacity(SAMPLES);
    let mut latches = [Latch::default(), Latch::default()];
    let mut warned_failure = false;
    loop {
        std::thread::sleep(Duration::from_secs(PERIOD));
        let at = start.elapsed().as_secs();
        let Some(s) = read(at) else {
            if let Some(cap) = pressure.update(None) {
                crate::cardmem::pressure_cap(cap);
                tracing::warn!("memory watch: pressure ceiling released; sample unavailable");
            }
            if !warned_failure {
                tracing::warn!("memory watch: sample unavailable; skipping");
                warned_failure = true;
            }
            continue;
        };
        warned_failure = false;
        if let Some(cap) = pressure.update(Some((s.used, s.budget))) {
            crate::cardmem::pressure_cap(cap);
            tracing::info!(cap_mib = cap / MB, active = cap != 0,
                vram_mib = s.used / MB, system_budget_mib = s.budget / MB,
                "memory watch: pressure ceiling changed (existing limits only)");
        }
        push(&mut ring, s);
        tracing::info!(
            seconds = s.at, vram_mib = s.used / MB, vram_budget_mib = s.budget / MB,
            vram_percent = pct(s.used, s.budget), shared_mib = s.shared / MB,
            private_mib = s.private / MB, working_mib = s.working / MB,
            commit_mib = s.commit / MB, commit_limit_mib = s.limit / MB,
            "memory watch: read-only sample"
        );
        if !full_window(&ring, at) { continue; }
        // Include the last sample at or before the window start; if there was
        // a missing observation, do not manufacture a zero.
        let from = at.saturating_sub(WINDOW);
        let Some(first) = ring.iter().rposition(|x| x.at >= SETTLE && x.at <= from) else { continue };
        let w: Vec<_> = ring.iter().skip(first).collect();
        if w.len() < 2 { continue; }
        let card: Vec<_> = w.iter().map(|x| (x.at, x.used)).collect();
        let private: Vec<_> = w.iter().map(|x| (x.at, x.private)).collect();
        let rates = [slope(&card), slope(&private)];
        let mut growth: Vec<_> = s.cats.iter().zip(w[0].cats.iter()).enumerate()
            .map(|(i, (&last, &first))| (i, last as i128 - first as i128)).collect();
        growth.sort_by_key(|&(_, d)| std::cmp::Reverse(d));
        for (i, label) in ["local VRAM", "process private bytes"].into_iter().enumerate() {
            if latches[i].passes(rates[i], WARN_MB_MIN) {
                tracing::warn!(metric = label, mib_per_min = rates[i],
                    largest_local_growth = category(growth[0].0),
                    local_growth_mib = (growth[0].1 / MB as i128) as i64,
                    "memory watch: sustained growth");
            }
        }
    }
}

pub(crate) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let on = std::env::var("LARP_MEM_WATCH").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
        if !on { return; }
        let asked = std::env::var("LARP_MEM_PRESSURE_PCT").ok();
        let threshold = pressure_threshold(asked.as_deref());
        if asked.as_deref().is_some_and(|v| !matches!(v.trim(), "" | "0")) && threshold.is_none() {
            tracing::warn!("memory watch: invalid LARP_MEM_PRESSURE_PCT (expected 0 or 85..99); read-only");
        }
        match std::thread::Builder::new().name("larp memory watch".into()).spawn(move || run(threshold)) {
            Ok(_) => tracing::info!(?threshold, "memory watch: sampling every 60 s; no ceiling unless threshold set"),
            Err(e) => tracing::warn!(error = %e, "memory watch: worker failed to start"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: u64) -> Sample {
        Sample { at, budget: 0, used: 0, shared: 0, private: 0, working: 0,
            commit: 0, limit: 0, cats: [0; CATS] }
    }

    #[test]
    fn slope_and_hysteresis() {
        let points: Vec<_> = (0..=30).map(|m| (m * 60, (5000 + 7 * m) * MB)).collect();
        assert!((slope(&points) - 7.0).abs() < 1e-9);
        assert_eq!(slope(&[]), 0.0);
        assert_eq!(pct(1, 0), 0);
        let mut l = Latch::default();
        assert_eq!([5.0, 25.0, 30.0, 12.0, 25.0, 9.0, 21.0].map(|v| l.passes(v, 20.0)),
            [false, true, false, false, false, false, true]);
    }

    #[test]
    fn pressure_is_opt_in_with_bounded_threshold() {
        for value in [None, Some(""), Some("0"), Some("84"), Some("100"), Some("oops")] {
            assert_eq!(pressure_threshold(value), None);
        }
        assert_eq!(pressure_threshold(Some(" 90 ")), Some(90));
        assert_eq!(pressure_threshold(Some("85")), Some(85));
        assert_eq!(pressure_threshold(Some("99")), Some(99));
        assert_eq!(Pressure::default().update(Some((999, 1000))), None);
    }

    #[test]
    fn pressure_requires_two_samples_and_releases_with_hysteresis() {
        let mut p = Pressure { threshold: Some(90), ..Pressure::default() };
        assert_eq!(p.update(Some((900, 1000))), None);
        assert_eq!(p.update(Some((890, 1000))), None); // reset trigger streak
        assert_eq!(p.update(Some((901, 1000))), None);
        assert_eq!(p.update(Some((920, 1000))), Some(920));
        assert_eq!(p.update(Some((970, 1000))), None); // no upward ratchet
        assert_eq!(p.cap, 920);
        assert_eq!(p.update(Some((850, 1000))), None);
        assert_eq!(p.update(Some((870, 1000))), None); // reset release streak
        assert_eq!(p.update(Some((840, 1000))), None);
        assert_eq!(p.update(Some((850, 1000))), Some(0));
        assert_eq!(p.cap, 0);
    }

    #[test]
    fn pressure_fails_open_when_budget_or_sample_is_missing() {
        let mut p = Pressure { threshold: Some(90), ..Pressure::default() };
        assert_eq!(p.update(Some((900, 1000))), None);
        assert_eq!(p.update(None), None);
        assert_eq!(p.update(Some((900, 1000))), None);
        assert_eq!(p.update(Some((900, 1000))), Some(900));
        assert_eq!(p.update(Some((900, 0))), Some(0));
        assert_eq!(p.update(Some((900, 1000))), None);
        assert_eq!(p.update(Some((900, 1000))), Some(900));
        assert_eq!(p.update(None), Some(0));
    }

    #[test]
    fn bounded_history_and_warmup() {
        let mut ring = VecDeque::with_capacity(SAMPLES);
        for m in 1..40 { push(&mut ring, sample(m * 60)); }
        assert!(!full_window(&ring, 39 * 60));
        push(&mut ring, sample(40 * 60));
        assert!(full_window(&ring, 40 * 60));
        for m in 41..=120 { push(&mut ring, sample(m * 60)); }
        assert_eq!(ring.len(), SAMPLES);
        assert_eq!(ring.front().unwrap().at, 60 * 60);
        assert!(full_window(&ring, 120 * 60));
    }
}
