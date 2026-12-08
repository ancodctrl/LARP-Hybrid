//! Opt-in reclamation of stale, explicitly named buffer descriptors (#905).
//! Adapted from DelusionFix v1.7.1 / Lakanya; exact per-slot observations
//! replace the donor's generation snapshot. Newer recording lists can read
//! a type-correct null for an ended record (experimental semantics).
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

fn enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = enabled(std::env::var("LARP_KEPT_SWEEP").ok().as_deref());
        if on { tracing::info!("kept sweep: enabled, idle-only stale buffer descriptor reclamation (#905)"); }
        on
    })
}

// Keep the exact native descriptor's format, stride and raw flag. The low
// bit makes zero unambiguously mean "not recorded"; bit 1 is UAV, bit 2 raw.
pub(super) fn shape(uav: bool, format: DXGI_FORMAT, stride: u32, raw: bool) -> u64 {
    if format.0 < 0 || format.0 > 0xffff || stride > 2048 { return 0; }
    1 | (u64::from(uav) << 1) | (u64::from(raw) << 2)
        | ((format.0 as u64) << 8) | (u64::from(stride) << 24)
}

fn parts(shape: u64) -> Option<(bool, DXGI_FORMAT, u32, bool)> {
    if shape & 1 == 0 || shape >> 36 != 0 || shape & 0xf8 != 0 { return None; }
    let uav = shape & 2 != 0;
    let raw = shape & 4 != 0;
    let format = DXGI_FORMAT(((shape >> 8) & 0xffff) as i32);
    let stride = (shape >> 24) as u32;
    if stride > 2048 || (raw && (format != DXGI_FORMAT_R32_TYPELESS || stride != 0))
        || (!raw && ((stride == 0) == (format == DXGI_FORMAT_UNKNOWN)))
        || stride % 4 != 0 { return None; }
    Some((uav, format, stride, raw))
}

enum Null {
    Srv(D3D12_SHADER_RESOURCE_VIEW_DESC),
    Uav(D3D12_UNORDERED_ACCESS_VIEW_DESC),
}
fn null_desc(shape: u64) -> Option<Null> {
    let (uav, format, stride, raw) = parts(shape)?;
    Some(if uav { Null::Uav(D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format, ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV {
            NumElements: 1, StructureByteStride: stride,
            Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAGS(0) },
            ..Default::default()
        } },
    }) } else { Null::Srv(D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format, ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV {
            NumElements: 1, StructureByteStride: stride,
            Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAGS(0) },
            ..Default::default()
        } },
    }) })
}
pub(super) fn write_null(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, shape: u64) -> bool {
    let Some(desc) = null_desc(shape) else { return false };
    // SAFETY: caller holds slot stripe, owns live heap, and serializes
    // against GPU execution. Null resource with an explicit valid desc.
    unsafe { match desc {
        Null::Srv(d) => device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&d), at),
        Null::Uav(d) => device.CreateUnorderedAccessView(None::<&ID3D12Resource>, None::<&ID3D12Resource>, Some(&d), at),
    } }
    true
}

/// Takes the held COM reference only after the slot has been overwritten.
/// The caller retires it on the existing submission retirement timeline.
pub(super) fn reclaim(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, shape: u64,
    kept: &mut Option<ID3D12Resource>) -> Option<ID3D12Resource> {
    let resource = kept.as_ref()?;
    // SAFETY: the caller holds the kept slot's lock and thus a live reference.
    if unsafe { resource.GetDesc() }.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER { return None; }
    if !write_null(device, at, shape) { return None; }
    kept.take()
}

pub(super) fn current_generation(made: u64) -> Option<u32> {
    let (i, _) = super::kept_audit::table_key(made)?;
    let views = super::VIEWS.try_lock().ok()?;
    views.list.get(i).map(|(_, generation)| *generation)
}

#[derive(Clone, Copy)]
pub(super) struct Candidate {
    pub(super) index: u32,
    made: u64,
    shape: u64,
    observed: u32,
}
impl Candidate {
    pub(super) fn new(index: u32, made: u64, shape: u64, current: Option<u32>) -> Option<Self> {
        let observed = current?;
        (parts(shape).is_some() && super::kept_audit::invalidated(made, Some(observed)))
            .then_some(Self { index, made, shape, observed })
    }
    pub(super) fn matches(self, made: u64, shape: u64, current: Option<u32>) -> bool {
        self.made == made && self.shape == shape && current == Some(self.observed)
            && super::kept_audit::invalidated(made, current)
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) cursor: u32,
    pub(super) stamp: Option<u64>,
    pub(super) pending: Vec<Candidate>,
}

/// Called at an idle, serialized submission boundary, never while a flight
/// is in progress. Each heap owns its own bounded candidate batch.
pub(crate) fn sweep() {
    let Ok(heaps) = super::SHADER_HEAPS.try_read() else { return };
    let mut swept = 0usize;
    for &(start, _, at) in heaps.iter() {
        // SAFETY: registry read lock pins the heap until this pass ends.
        let heap = unsafe { &*(at as *const super::Heap) };
        if let (false, Some(Some(host)), Some(step)) = (heap.samplers(), heap.host.get(), super::increment(heap.desc.kind)) {
            swept += host.sweep_kept(start, u64::from(step));
        }
    }
    drop(heaps);
    static SWEPT: AtomicU64 = AtomicU64::new(0);
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let total = SWEPT.fetch_add(swept as u64, Relaxed) + swept as u64;
    let now = crate::host::now_ms();
    if total > 0 && now >= TOLD.load(Relaxed) + 60_000 {
        TOLD.store(now, Relaxed);
        tracing::info!(total, "kept sweep: stale buffer slots reclaimed (not unique allocations)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_off_and_revalidates_exact_slot_generation_and_shape() {
        assert!(!enabled(None));
        assert!(enabled(Some("1")));
        assert!(!enabled(Some("0")));
        let key = |g: u32| u64::from(g) << 32 | 17;
        let raw = shape(false, DXGI_FORMAT_R32_TYPELESS, 0, true);
        let other = shape(true, DXGI_FORMAT_R32_UINT, 0, false);
        let c = Candidate::new(7, key(2), raw, Some(3)).unwrap();
        assert!(c.matches(key(2), raw, Some(3)));
        assert!(!c.matches(key(3), raw, Some(3)));
        assert!(!c.matches(key(2), raw, Some(4)));
        assert!(!c.matches(key(2), raw, None));
        assert!(!c.matches(key(2), other, Some(3)));
        assert!(Candidate::new(7, key(2), raw, Some(2)).is_none());
        assert!(Candidate::new(7, key(0), raw, Some(3)).is_none());
        assert!(Candidate::new(7, key(1 << super::super::KIND_SHIFT), raw, Some(3)).is_none());
        assert!(Candidate::new(7, key(2), 0, Some(3)).is_none());
        assert!(Candidate::new(7, key(2), raw, None).is_none());
        assert!(Candidate::new(7, key((1 << super::super::KIND_SHIFT)-1), raw, Some(1)).is_some());
    }
    #[test]
    fn nulls_preserve_native_raw_structured_and_typed_shape() {
        for (format, stride, raw) in [(DXGI_FORMAT_R32_TYPELESS, 0, true),
            (DXGI_FORMAT_UNKNOWN, 16, false), (DXGI_FORMAT_R32_UINT, 0, false),
            (DXGI_FORMAT_R32_SINT, 0, false), (DXGI_FORMAT_R32_FLOAT, 0, false),
            (DXGI_FORMAT_R16G16B16A16_FLOAT, 0, false)] {
            let Null::Srv(srv) = null_desc(shape(false, format, stride, raw)).unwrap() else { panic!() };
            let Null::Uav(uav) = null_desc(shape(true, format, stride, raw)).unwrap() else { panic!() };
            assert_eq!(srv.Format, format);
            assert_eq!(uav.Format, format);
            assert_eq!(srv.ViewDimension, D3D12_SRV_DIMENSION_BUFFER);
            assert_eq!(uav.ViewDimension, D3D12_UAV_DIMENSION_BUFFER);
            // SAFETY: descriptors' active union member is Buffer.
            unsafe {
                let s = srv.Anonymous.Buffer;
                let u = uav.Anonymous.Buffer;
                assert_eq!(s.NumElements, 1); assert_eq!(u.NumElements, 1);
                assert_eq!(s.StructureByteStride, stride); assert_eq!(u.StructureByteStride, stride);
                assert_eq!(s.Flags.0 != 0, raw); assert_eq!(u.Flags.0 != 0, raw);
            }
        }
        assert!(null_desc(0).is_none());
        assert!(null_desc(shape(false, DXGI_FORMAT_UNKNOWN, 0, false)).is_none());
        assert!(null_desc(shape(false, DXGI_FORMAT_R32_UINT, 16, false)).is_none());
    }
    #[test]
    #[ignore = "requires an isolated RTX 3070 D3D12 device"]
    fn reclaims_native_buffer_slots_on_rtx3070() -> windows::core::Result<()> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        use windows::core::Interface;
        // Enable debug messages if Graphics Tools is installed. The hardware
        // probe also works on a machine without that optional component.
        let mut debug: Option<ID3D12Debug> = None;
        unsafe { if D3D12GetDebugInterface(&mut debug).is_ok() {
            if let Some(debug) = debug { debug.EnableDebugLayer(); }
        } }
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut device = None;
        for i in 0..32 {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
            let desc = unsafe { adapter.GetDesc1()? };
            if desc.VendorId == 0x10de && String::from_utf16_lossy(&desc.Description).trim_end_matches('\0') == "NVIDIA GeForce RTX 3070" {
                let mut candidate: Option<ID3D12Device> = None;
                unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut candidate)?; }
                device = candidate;
                break;
            }
        }
        let device = device.expect("RTX 3070 not found");
        let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, ..Default::default()
        })? };
        let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let info: Option<ID3D12InfoQueue> = device.cast().ok();
        let mut resource = None;
        unsafe { device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default()
        }, D3D12_HEAP_FLAG_NONE, &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: 256, Height: 1,
            DepthOrArraySize: 1, MipLevels: 1, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        }, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)?; }
        let resource: ID3D12Resource = resource.expect("buffer");
        let original_refs = crate::host::references(&resource);
        if let Some(q) = &info { unsafe { q.ClearStoredMessages(); } }
        let mut count = 0;
        for (format, stride, raw) in [(DXGI_FORMAT_R32_TYPELESS, 0, true),
            (DXGI_FORMAT_UNKNOWN, 16, false), (DXGI_FORMAT_R32_UINT, 0, false),
            (DXGI_FORMAT_R32_SINT, 0, false), (DXGI_FORMAT_R32_FLOAT, 0, false)] {
            for uav in [false, true] {
                let key = shape(uav, format, stride, raw);
                // Write a real descriptor into a shader-visible slot, then
                // use the production reclaim path to replace it with null.
                unsafe { match null_desc(key).unwrap() {
                    Null::Srv(d) => device.CreateShaderResourceView(&resource, Some(&d), at),
                    Null::Uav(d) => device.CreateUnorderedAccessView(&resource, None::<&ID3D12Resource>, Some(&d), at),
                } }
                let mut kept = Some(resource.clone());
                assert!(reclaim(&device, at, 0, &mut kept).is_none());
                assert!(kept.is_some());
                let retired = reclaim(&device, at, key, &mut kept).expect("actual reference taken");
                assert!(kept.is_none());
                assert_eq!(retired.as_raw(), resource.as_raw());
                drop(retired);
                assert_eq!(crate::host::references(&resource), original_refs);
                unsafe { device.GetDeviceRemovedReason()?; }
                count += 1;
            }
        }
        if let Some(q) = &info {
            assert_eq!(unsafe { q.GetNumStoredMessages() }, 0, "D3D12 debug messages during reclamation");
        }
        println!("KEPT_SWEEP_RTX3070: {count} native descriptor replacements and COM releases; debug layer={}", info.is_some());
        Ok(())
    }

}
