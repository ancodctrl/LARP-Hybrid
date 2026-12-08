use std::ffi::OsStr;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

// Adapted from mcNapster/larp-swizz, commit 784d944510fded39c676ebefe12fc8e59eddf547.
fn mode(value: Option<&OsStr>) -> Result<Option<D3D12_BACKGROUND_PROCESSING_MODE>, ()> {
    let Some(value) = value else { return Ok(None) };
    match value.to_str().map(str::trim) {
        Some("off") => Ok(Some(
            D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK,
        )),
        Some("no-profiling") => Ok(Some(
            D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_PROFILING_BY_SYSTEM,
        )),
        _ => Err(()),
    }
}

fn apply(
    device: &ID3D12Device,
    mode: D3D12_BACKGROUND_PROCESSING_MODE,
) -> windows::core::Result<()> {
    let device = device.cast::<ID3D12Device6>()?;
    // SAFETY: the selected device is live; both optional pointer arguments are null.
    unsafe {
        device.SetBackgroundProcessingMode(mode, D3D12_MEASUREMENTS_ACTION_KEEP_ALL, None, None)
    }
}

pub(super) fn configure(device: &ID3D12Device) {
    let value = std::env::var_os("LARP_D3D12_BACKGROUND");
    match mode(value.as_deref()) {
        Ok(None) => {}
        Err(()) => tracing::warn!(
            ?value,
            "invalid LARP_D3D12_BACKGROUND; using driver default"
        ),
        Ok(Some(mode)) => match apply(device, mode) {
            Ok(()) => tracing::info!(?value, "D3D12 background processing request accepted"),
            Err(error) => {
                tracing::warn!(?value, %error, "D3D12 background processing request failed; continuing")
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_configuration() {
        assert_eq!(mode(None), Ok(None));
        assert_eq!(
            mode(Some(OsStr::new(" off "))),
            Ok(Some(
                D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK
            ))
        );
        assert_eq!(
            mode(Some(OsStr::new("no-profiling"))),
            Ok(Some(
                D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_PROFILING_BY_SYSTEM
            ))
        );
        for value in ["", "OFF", "0", "default"] {
            assert!(mode(Some(OsStr::new(value))).is_err());
        }
    }

    #[test]
    #[ignore = "requires the selected NVIDIA GeForce RTX 3070 and Developer Mode"]
    fn background_rtx3070_probe() -> windows::core::Result<()> {
        use windows::Win32::Graphics::Dxgi::*;
        // SAFETY: use the production adapter selection, then resolve that live device's LUID.
        let (device, desc) = unsafe {
            let device = super::super::create_host_device()?;
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid())?;
            (device, adapter.GetDesc1()?)
        };
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        assert_eq!(
            (desc.VendorId, name.as_str()),
            (0x10de, "NVIDIA GeForce RTX 3070")
        );
        let mut results = Vec::new();
        for value in ["off", "no-profiling"] {
            let result = apply(&device, mode(Some(OsStr::new(value))).unwrap().unwrap());
            println!("{name} {value}: {result:?}");
            results.push(result);
        }
        for result in results {
            result?;
        }
        Ok(())
    }
}
