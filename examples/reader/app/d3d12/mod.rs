//! Hardware Skia Ganesh; all device and swap-chain work stays on the render worker.
mod device;
pub(super) mod proof;
pub(super) mod window;
pub(super) mod worker;

use super::{perf, presenter::Drawn};
use skia_safe::{
    gpu::{self, d3d, DirectContext, FlushInfo, Protected, SurfaceOrigin, SyncCpu},
    surfaces::BackendSurfaceAccess,
    Canvas, ColorType, PixelGeometry, Surface, SurfaceProps, SurfacePropsFlags,
};
use std::io;
use windows::{
    core::Interface,
    Win32::{
        Foundation::{DXGI_STATUS_OCCLUDED, HWND},
        Graphics::{
            Direct3D12::*,
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC},
                *,
            },
        },
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObject,
};

const BUFFERS: u32 = 2;
const FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

pub(super) struct Gpu {
    // Wrapped surfaces must drop before the chain and their context.
    surfaces: Vec<Surface>,
    context: DirectContext,
    chain: IDXGISwapChain3,
    queue: ID3D12CommandQueue,
    device: ID3D12Device,
    adapter: Option<IDXGIAdapter3>,
    fence: ID3D12Fence,
    slot: FrameSlot,
    size: (u32, u32),
    submitted: u64,
    have_slot: bool,
    simulate_loss: bool,
}

// DXGI gives the caller ownership of the frame-latency event handle.
struct FrameSlot(HANDLE);

impl Drop for FrameSlot {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Gpu {
    pub(super) fn new(child: isize, size: (u32, u32)) -> io::Result<Self> {
        let timing = perf::start();
        let fault = std::env::var("JADE_READER_D3D12_FAULT").ok();
        if fault.as_deref() == Some("init") {
            return Err(io::Error::other("test: forced initialization failure"));
        }
        let create = || -> Result<_, Box<dyn std::error::Error>> {
            let create_device = perf::start();
            let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }?;
            let (adapter, device) = device::open(&factory)?;
            perf::duration("d3d12_create_device", create_device);
            let create_queue = perf::start();
            let queue: ID3D12CommandQueue =
                unsafe { device.CreateCommandQueue(&Default::default()) }?;
            let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
            perf::duration("d3d12_create_queue_fence", create_queue);
            let create_context = perf::start();
            let backend = d3d::BackendContext {
                adapter: adapter.clone(),
                device: device.clone(),
                queue: queue.clone(),
                memory_allocator: None,
                protected_context: Protected::No,
            };
            let mut context = unsafe { gpu::direct_contexts::make_d3d(&backend, None) }
                .ok_or("could not initialize Skia D3D12")?;
            perf::duration("d3d12_create_context", create_context);
            let create_chain = perf::start();
            let child = HWND(child as _);
            let chain: IDXGISwapChain3 = unsafe {
                factory.CreateSwapChainForHwnd(
                    &queue,
                    child,
                    &DXGI_SWAP_CHAIN_DESC1 {
                        Width: size.0,
                        Height: size.1,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: BUFFERS,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                        Flags: FLAGS.0 as u32,
                        ..Default::default()
                    },
                    None,
                    None,
                )
            }?
            .cast()?;
            unsafe { factory.MakeWindowAssociation(child, DXGI_MWA_NO_ALT_ENTER) }?;
            unsafe { chain.SetMaximumFrameLatency(1) }?;
            let event = unsafe { chain.GetFrameLatencyWaitableObject() }.0;
            if event.is_null() {
                return Err("DXGI did not return a frame event".into());
            }
            let slot = FrameSlot(event);
            perf::duration("d3d12_create_chain", create_chain);
            let wrap = perf::start();
            let surfaces = buffers(&mut context, &chain, size)?;
            perf::duration("d3d12_wrap_buffers", wrap);
            Ok(Self {
                surfaces,
                context,
                chain,
                queue,
                device,
                adapter: adapter.cast().ok(),
                fence,
                slot,
                size,
                submitted: 0,
                have_slot: false,
                simulate_loss: fault.as_deref() == Some("runtime"),
            })
        };
        let gpu = create().map_err(|error| io::Error::other(error.to_string()))?;
        perf::duration("d3d12_init", timing);
        gpu.trace_memory("attach");
        Ok(gpu)
    }

    pub(super) fn prepare(&mut self, size: (u32, u32)) -> io::Result<bool> {
        let completed = unsafe { self.fence.GetCompletedValue() };
        if completed == u64::MAX || self.simulate_loss && self.submitted >= 2 {
            return Err(io::Error::other(if self.simulate_loss {
                "test: simulated device loss"
            } else {
                "D3D12 device lost"
            }));
        }
        if self.size != size {
            if completed < self.submitted {
                perf::record(
                    "d3d12_fence_defer",
                    format_args!("completed={completed} queued={}", self.submitted),
                );
                return Ok(false);
            }
            let start = perf::start();
            self.context.check_async_work_completion();
            self.surfaces.clear();
            // No frame still has a view of the old swap-chain buffers.
            unsafe {
                self.chain
                    .ResizeBuffers(BUFFERS, size.0, size.1, DXGI_FORMAT_R8G8B8A8_UNORM, FLAGS)
            }
            .map_err(io::Error::other)?;
            self.surfaces = buffers(&mut self.context, &self.chain, size)?;
            self.size = size;
            perf::duration("resize_dxgi", start);
        }
        if !self.have_slot {
            self.have_slot = match unsafe { WaitForSingleObject(self.slot.0, 0) } {
                WAIT_OBJECT_0 => true,
                WAIT_TIMEOUT => {
                    perf::record(
                        "d3d12_slot_defer",
                        format_args!("queued={}", self.submitted),
                    );
                    false
                }
                _ => return Err(io::Error::last_os_error()),
            };
        }
        Ok(self.have_slot)
    }

    pub(super) fn paint(
        &mut self,
        draw: impl FnOnce(&Canvas),
        proof: Option<proof::Proof>,
    ) -> io::Result<Drawn> {
        debug_assert!(self.have_slot);
        let index = unsafe { self.chain.GetCurrentBackBufferIndex() } as usize;
        let start = perf::start();
        let surface = &mut self.surfaces[index];
        draw(surface.canvas());
        perf::duration("paint", start);
        if let Some(proof) = proof {
            proof.capture(surface);
        }
        let present = perf::start();
        let flush = perf::start();
        self.context
            .flush_surface_with_access(
                surface,
                BackendSurfaceAccess::Present,
                &FlushInfo::default(),
            )
            .map_err(io::Error::other)?;
        perf::duration("d3d12_flush", flush);
        let submit = perf::start();
        if !self.context.submit(SyncCpu::No) {
            return Err(io::Error::other("Skia could not submit D3D12 commands"));
        }
        perf::duration("d3d12_submit", submit);
        let dxgi = perf::start();
        let hr = unsafe { self.chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        perf::duration("d3d12_present", dxgi);
        self.have_slot = false;
        self.submitted += 1;
        let signal = perf::start();
        unsafe { self.queue.Signal(&self.fence, self.submitted) }.map_err(io::Error::other)?;
        perf::duration("d3d12_signal", signal);
        perf::duration("present", present);
        if self.submitted == 1 || present.is_some_and(|at| at.elapsed().as_millis() >= 8) {
            self.trace_memory("submitted");
        }
        if hr == DXGI_STATUS_OCCLUDED {
            perf::record("d3d12_occluded", format_args!("not presented"));
            return Ok(Drawn::Idle);
        }
        if hr == DXGI_ERROR_WAS_STILL_DRAWING {
            perf::record("d3d12_busy", format_args!("retry"));
            return Ok(Drawn::Deferred);
        }
        hr.ok().map_err(io::Error::other)?;
        Ok(Drawn::Presented)
    }

    fn trace_memory(&self, stage: &str) {
        if perf::start().is_none() {
            return;
        }
        let usage = self.context.resource_cache_usage();
        let (local, non_local) = self.memory().unwrap_or_default();
        let purgeable = self.context.resource_cache_purgeable_bytes();
        perf::record("d3d12_resources", format_args!(
            "stage={stage} size={}x{} frame={} cache={usage:?} purgeable={purgeable} local={local} non_local={non_local}",
            self.size.0, self.size.1, self.submitted,
        ));
    }

    pub(super) fn memory(&self) -> Option<(u64, u64)> {
        device::memory(self.adapter.as_ref()?)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // The render worker owns this context; never ask the Win32 event loop to wait on a fence.
        if unsafe { self.device.GetDeviceRemovedReason() }.is_err() {
            self.context.abandon();
        }
    }
}

fn buffers(
    context: &mut DirectContext,
    chain: &IDXGISwapChain3,
    size: (u32, u32),
) -> io::Result<Vec<Surface>> {
    let props = SurfaceProps::new(SurfacePropsFlags::default(), PixelGeometry::Unknown);
    (0..BUFFERS)
        .map(|i| {
            let resource: ID3D12Resource =
                unsafe { chain.GetBuffer(i) }.map_err(io::Error::other)?;
            let info = d3d::TextureResourceInfo {
                format: DXGI_FORMAT_R8G8B8A8_UNORM,
                resource_state: D3D12_RESOURCE_STATE_PRESENT,
                ..d3d::TextureResourceInfo::from_resource(resource)
            };
            let target =
                gpu::backend_render_targets::make_d3d((size.0 as i32, size.1 as i32), &info);
            gpu::surfaces::wrap_backend_render_target(
                context,
                &target,
                SurfaceOrigin::TopLeft,
                ColorType::RGBA8888,
                None,
                Some(&props),
            )
            .ok_or_else(|| io::Error::other("could not wrap the D3D12 back buffer"))
        })
        .collect()
}
