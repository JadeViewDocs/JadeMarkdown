//! Select a hardware adapter. The example never requests WARP.
use std::io;
use windows::{
    core::Interface,
    Win32::Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_11_0,
        Direct3D12::{D3D12CreateDevice, ID3D12Device},
        Dxgi::*,
    },
};

pub(super) fn open(factory: &IDXGIFactory4) -> io::Result<(IDXGIAdapter1, ID3D12Device)> {
    let preference = factory.cast::<IDXGIFactory6>().ok();
    for n in 0.. {
        let adapter: IDXGIAdapter1 = match unsafe {
            match &preference {
                Some(factory) => {
                    factory.EnumAdapterByGpuPreference(n, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                }
                None => factory.EnumAdapters1(n),
            }
        } {
            Ok(adapter) => adapter,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(io::Error::other(e)),
        };
        let desc = unsafe { adapter.GetDesc1() }.map_err(io::Error::other)?;
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        if !physical(desc.Flags, desc.VendorId, desc.DeviceId, &name) {
            continue;
        }
        let mut device = None;
        if unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.is_ok() {
            if let Some(device) = device {
                super::super::perf::record(
                    "d3d12_adapter",
                    format_args!(
                        "name={name:?} luid={:08x}:{:08x} vendor=0x{:04x} device=0x{:04x}",
                        desc.AdapterLuid.HighPart as u32,
                        desc.AdapterLuid.LowPart,
                        desc.VendorId,
                        desc.DeviceId,
                    ),
                );
                return Ok((adapter, device));
            }
        }
    }
    Err(io::Error::other("no hardware D3D12 adapter"))
}

fn physical(flags: u32, vendor: u32, device: u32, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    flags & (DXGI_ADAPTER_FLAG_REMOTE.0 | DXGI_ADAPTER_FLAG_SOFTWARE.0) as u32 == 0
        && vendor != 0
        && device != 0
        && !name.contains("virtual")
        && !name.contains("remote")
        && !name.contains("microsoft basic")
}

pub(super) fn memory(adapter: &IDXGIAdapter3) -> Option<(u64, u64)> {
    let usage = |group| {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        unsafe { adapter.QueryVideoMemoryInfo(0, group, &mut info) }.ok()?;
        Some(info.CurrentUsage)
    };
    Some((
        usage(DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?,
        usage(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_software_remote_and_virtual_adapters() {
        assert!(physical(
            0,
            0x8086,
            0xe20b,
            "Intel(R) Arc(TM) B580 Graphics"
        ));
        assert!(!physical(DXGI_ADAPTER_FLAG_REMOTE.0 as u32, 1, 1, "Device"));
        assert!(!physical(
            DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32,
            1,
            1,
            "Device"
        ));
        assert!(!physical(0, 1, 1, "GameViewer Virtual Display Adapter"));
        assert!(!physical(0, 0, 1, "Unknown device"));
    }
}
