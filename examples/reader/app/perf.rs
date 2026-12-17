//! Opt-in message-loop timings; submission is not compositor or display timing.
use std::{
    fmt::Arguments,
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Instant,
};

const MAX_TRACE_BYTES: usize = 1024 * 1024;

struct Trace {
    path: PathBuf,
    started: Instant,
    lines: Mutex<Vec<u8>>,
}

fn trace() -> Option<&'static Trace> {
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            Some(Trace {
                path: std::env::var_os("JADE_READER_TRACE_FILE")?.into(),
                started: Instant::now(),
                lines: Mutex::new(Vec::new()),
            })
        })
        .as_ref()
}

pub(super) fn start() -> Option<Instant> {
    trace().map(|_| Instant::now())
}

pub(super) fn duration(event: &str, since: Option<Instant>) {
    if let Some(since) = since {
        record(
            event,
            format_args!("elapsed_ms={:.3}", since.elapsed().as_secs_f64() * 1000.0),
        );
    }
}

pub(super) fn record(event: &str, fields: Arguments<'_>) {
    let Some(trace) = trace() else { return };
    let at = trace.started.elapsed().as_secs_f64() * 1000.0;
    let mut lines = trace.lines.lock().unwrap_or_else(|e| e.into_inner());
    if lines.len() < MAX_TRACE_BYTES {
        let _ = writeln!(lines, "{at:.3} {event} {fields}");
    }
}

pub(super) fn flush() {
    if let Some(trace) = trace() {
        let lines = trace.lines.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::write(&trace.path, &*lines);
    }
}

impl super::Reader {
    pub(super) fn trace_resources(&self, stage: &str) {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::GetCurrentProcess,
        };
        if trace().is_none() {
            return;
        }
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = std::mem::size_of_val(&memory) as u32;
        let measured = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                size,
            )
        } != 0;
        let canvas = self
            .native
            .as_ref()
            .filter(|n| !n.buffer.is_gpu())
            .map_or(0, |n| n.size.0 as usize * n.size.1 as usize * 4);
        let gpu = self.native.as_ref().and_then(|n| n.buffer.gpu_memory());
        let (gpu_local, gpu_non_local) = gpu.unwrap_or_default();
        let gpu_measured = gpu.is_some();
        let blocks = self.index_layout().map_or(0, |l| l.block_at(f32::INFINITY));
        let layout_bytes = self.layout.as_ref().map_or(0, |l| l.block_buffer_bytes());
        let preview_bytes = self
            .resize_view
            .as_ref()
            .map_or(0, |view| view.block_buffer_bytes());
        let hot_bytes = self.jump.hot.as_ref().map_or(0, |p| p.layout.block_buffer_bytes());
        let reflow_bytes = self
            .reflow
            .as_ref()
            .map_or(0, |job| job.block_buffer_bytes());
        #[cfg(feature = "syntax")]
        let (highlight, assets) = jade_markdown::Layout::highlight_diagnostics();
        #[cfg(not(feature = "syntax"))]
        let (highlight, assets) = ([0usize; 3], None::<std::time::Duration>);
        record(
            "memory",
            format_args!(
                "stage={stage} valid={measured} private_bytes={} working_set={} peak_working_set={} source_bytes={} dib_bytes={canvas} gpu_measured={gpu_measured} gpu_local_bytes={gpu_local} gpu_non_local_bytes={gpu_non_local} layout_blocks={blocks} reflow={} document={} layout={} block_buffer_bytes={layout_bytes} preview_buffer_bytes={preview_bytes} hot_view_bytes={hot_bytes} reflow_buffer_bytes={reflow_bytes} span_cache_bytes={} highlight_job_source_bytes={} highlight_ready_bytes={} syntax_asset_ms={:.3}",
                memory.PrivateUsage, memory.WorkingSetSize, memory.PeakWorkingSetSize, self.source.len(), self.reflow.is_some(),
                self.revision.document, self.revision.layout, highlight[0], highlight[1], highlight[2],
                assets.map_or(0.0, |time| time.as_secs_f64() * 1000.0)
            ),
        );
    }
}
