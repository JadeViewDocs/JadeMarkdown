//! Connect the same Canvas drawing to the CPU DIB or an optional swap chain.
use super::{perf, surface::Surface};
use skia_safe::{surfaces, AlphaType, Canvas, ColorType, ImageInfo};
use std::{io, num::NonZeroU32, sync::Arc};
use winit::window::Window;

#[cfg(feature = "reader-d3d12")]
pub(super) use super::d3d12::worker::Target;
#[cfg(feature = "reader-d3d12")]
use super::d3d12::worker::{self, Progress, Upgrade, Worker};
#[cfg(not(feature = "reader-d3d12"))]
pub(super) struct Target;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Drawn {
    Idle,
    Deferred,
    Presented,
}

enum Backend {
    Cpu(Surface),
    #[cfg(feature = "reader-d3d12")]
    Gpu(Worker),
}

pub(super) struct Presenter {
    backend: Backend,
    warning: Option<String>,
    retire_child: bool,
    show_child: bool,
    #[cfg(feature = "reader-d3d12")]
    upgrade: Option<Upgrade>,
    #[cfg(feature = "reader-d3d12")]
    serial: u64,
    #[cfg(feature = "reader-d3d12")]
    proof: Option<super::d3d12::proof::Proof>,
}

impl Presenter {
    pub(super) fn new(
        window: Arc<Window>,
        hwnd: isize,
        target: Result<Option<Target>, String>,
    ) -> io::Result<Self> {
        let (pending, warning) = match target {
            Ok(pending) => (pending, None),
            Err(error) => (None, Some(error)),
        };
        let backend = Backend::Cpu(Surface::new(window, hwnd)?);
        perf::record("backend", format_args!("cpu"));
        if let Some(error) = &warning {
            perf::record("backend_fallback", format_args!("{error}"));
        }
        #[cfg(not(feature = "reader-d3d12"))]
        let _ = pending;
        Ok(Self {
            backend,
            warning,
            retire_child: false,
            show_child: false,
            #[cfg(feature = "reader-d3d12")]
            upgrade: pending.map(Upgrade::Start),
            #[cfg(feature = "reader-d3d12")]
            serial: 0,
            #[cfg(feature = "reader-d3d12")]
            proof: super::d3d12::proof::Proof::from_env(),
        })
    }

    fn fallback_notice(&mut self, error: io::Error) {
        perf::record("backend_fallback", format_args!("{error}"));
        self.warning = Some(error.to_string());
        self.show_child = false;
        self.retire_child = true;
    }

    pub(super) fn recover(
        &mut self,
        window: Arc<Window>,
        hwnd: isize,
        error: io::Error,
    ) -> io::Result<()> {
        if !self.is_gpu() {
            return Err(error);
        }
        self.backend = Backend::Cpu(Surface::new(window, hwnd)?);
        self.fallback_notice(error);
        Ok(())
    }

    pub(super) fn prepare(&mut self, _size: (u32, u32)) -> io::Result<bool> {
        #[cfg(feature = "reader-d3d12")]
        if let Some(upgrade) = self.upgrade.take() {
            match upgrade.poll(self.serial, _size) {
                Ok(Progress::Active(worker)) => {
                    // The candidate presented the same size and frame as the CPU.
                    self.backend = Backend::Gpu(worker);
                    self.show_child = true;
                    perf::record("backend", format_args!("d3d12"));
                }
                Ok(Progress::Waiting(next)) => self.upgrade = Some(next),
                Err(error) => self.fallback_notice(error),
            }
        }
        match &mut self.backend {
            Backend::Cpu(_) => Ok(true),
            #[cfg(feature = "reader-d3d12")]
            Backend::Gpu(gpu) => {
                let start = perf::start();
                let ready = gpu.call(move |g| g.prepare(_size));
                perf::duration("d3d12_prepare", start);
                ready
            }
        }
    }

    pub(super) fn paint(
        &mut self,
        size: (NonZeroU32, NonZeroU32),
        changed: bool,
        _selected: bool,
        draw: impl FnOnce(&Canvas),
    ) -> io::Result<Drawn> {
        #[cfg(feature = "reader-d3d12")]
        {
            let bounds = (size.0.get(), size.1.get());
            if let Backend::Gpu(gpu) = &self.backend {
                let picture = worker::record(bounds, draw)?;
                let proof = take_proof(&mut self.proof, _selected);
                return gpu.paint(picture, proof);
            }
            if self.upgrade.as_ref().is_some_and(Upgrade::wants_picture) {
                let picture = worker::record(bounds, draw)?;
                let result = self.paint_cpu(size, changed, _selected, |canvas| {
                    canvas.draw_picture(&picture, None, None);
                })?;
                self.after_cpu_frame(bounds, Some(picture));
                return Ok(result);
            }
        }
        let result = self.paint_cpu(size, changed, _selected, draw)?;
        #[cfg(feature = "reader-d3d12")]
        self.after_cpu_frame((size.0.get(), size.1.get()), None);
        Ok(result)
    }

    #[cfg(feature = "reader-d3d12")]
    fn after_cpu_frame(&mut self, size: (u32, u32), picture: Option<skia_safe::Picture>) {
        self.serial = self.serial.wrapping_add(1);
        if let Some(upgrade) = self.upgrade.take() {
            match upgrade.after_cpu(size, self.serial, picture) {
                Ok(next) => self.upgrade = Some(next),
                Err(error) => self.fallback_notice(error),
            }
        }
    }

    fn paint_cpu(
        &mut self,
        size: (NonZeroU32, NonZeroU32),
        changed: bool,
        _selected: bool,
        draw: impl FnOnce(&Canvas),
    ) -> io::Result<Drawn> {
        let Backend::Cpu(cpu) = &mut self.backend else {
            unreachable!("CPU presenter")
        };
        if changed {
            let resize = perf::start();
            cpu.resize(size.0, size.1)?;
            perf::duration("resize_dib", resize);
        }
        let paint = perf::start();
        let width = size.0.get();
        let pixels = cpu.pixels_mut()?;
        {
            let info = ImageInfo::new(
                (width as i32, size.1.get() as i32),
                ColorType::BGRA8888,
                AlphaType::Opaque,
                None,
            );
            let mut raster = surfaces::wrap_pixels(&info, pixels, width as usize * 4, None)
                .ok_or_else(|| io::Error::other("unable to wrap the CPU window surface"))?;
            draw(raster.canvas());
            #[cfg(feature = "reader-d3d12")]
            if self.upgrade.is_none() {
                if let Some(proof) = take_proof(&mut self.proof, _selected) {
                    proof.capture(&mut raster);
                }
            }
        }
        perf::duration("paint", paint);
        let present = perf::start();
        cpu.present()?;
        perf::duration("present", present);
        Ok(Drawn::Presented)
    }

    pub(super) fn is_gpu(&self) -> bool {
        match self.backend {
            Backend::Cpu(_) => false,
            #[cfg(feature = "reader-d3d12")]
            Backend::Gpu(_) => true,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        if self.is_gpu() {
            return "D3D12 / Skia     F12 to hide";
        }
        #[cfg(feature = "reader-d3d12")]
        if self.upgrade.is_some() {
            return "CPU / preparing D3D12";
        }
        "CPU / Skia     F12 to hide"
    }

    pub(super) fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub(super) fn take_retired_child(&mut self) -> bool {
        std::mem::take(&mut self.retire_child)
    }

    pub(super) fn take_ready_child(&mut self) -> bool {
        std::mem::take(&mut self.show_child)
    }

    pub(super) fn gpu_memory(&self) -> Option<(u64, u64)> {
        match &self.backend {
            Backend::Cpu(_) => None,
            #[cfg(feature = "reader-d3d12")]
            Backend::Gpu(gpu) => gpu.call(|g| Ok(g.memory())).ok().flatten(),
        }
    }
}

#[cfg(feature = "reader-d3d12")]
fn take_proof(
    proof: &mut Option<super::d3d12::proof::Proof>,
    selected: bool,
) -> Option<super::d3d12::proof::Proof> {
    proof
        .as_ref()
        .is_some_and(|p| p.ready(selected))
        .then(|| proof.take())
        .flatten()
}
