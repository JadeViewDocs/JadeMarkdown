//! Adapt the library's serial render queue to winit without blocking its message pump.
use super::{cache, navigation_probe, perf, presenter::Drawn, probe, reader, Reader};
use jade_markdown::{
    accessibility::windows::{Mailbox, Provider, Request},
    Event, RenderExecutor, RenderMode, Renderer,
};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, Ime, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowId},
};

enum Wake {
    Repaint,
    RetryPaint,
    RetireGpuChild,
    ShowGpuChild,
    RenderStopped,
    Accessibility { window: WindowId, request: Request },
    AccessibilityFrame,
    Navigation,
    NavigationProbeResize,
    ContinueReflow,
    Finished(Result<(), String>),
    CheckPump(mpsc::Sender<()>),
    Probe(probe::Observation),
}

#[derive(Default)]
struct Frame {
    queued: bool,
    reflow: bool,
    paint: bool,
    input: Vec<(WindowEvent, Instant)>,
    accessibility: Vec<Request>,
}

struct Host {
    file: Option<PathBuf>,
    smoke: bool,
    probe_first: bool,
    probe_window: Option<probe::Script>,
    probe_navigation: bool,
    probe_navigation_input: bool,
    navigation: cache::Options,
    at_y: Option<f32>,
    inner_width: u32,
    mode: RenderMode,
    request_gpu: bool,
    #[cfg(feature = "reader-d3d12")]
    gpu_child: Option<super::d3d12::window::Target>,
    proxy: EventLoopProxy<Wake>,
    accessibility: Option<Provider>,
    accessibility_pending: Arc<Mailbox>,
    window: Option<Arc<Window>>,
    rendering: Option<RenderExecutor<Reader>>,
    frame: Arc<Mutex<Frame>>,
    error: Option<String>,
    closing: bool,
    width: u32,
    resize_deadline: Option<Instant>,
    paint_deadline: Option<Instant>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    super::perf::record("startup", format_args!("reader"));
    let loop_ = EventLoop::<Wake>::with_user_event().build()?;
    let mut file = None;
    let mut smoke = false;
    let mut probe_first = false;
    let mut mode = RenderMode::default();
    let mut request_gpu = false;
    let mut probe_window = false;
    let mut alternate = None;
    let mut navigation = cache::Options::default();
    let mut at_y = None;
    let mut probe_navigation = false;
    let mut probe_navigation_input = false;
    let mut inner_width = 992;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--smoke") => smoke = true,
            Some("--probe-first-screen") => {
                smoke = true;
                probe_first = true;
            }
            Some("--probe-window") => probe_window = true,
            Some("--probe-switch") => {
                probe_window = true;
                alternate = Some(PathBuf::from(args.next().ok_or("missing alternate file")?));
            }
            Some("--no-render-thread") => mode = RenderMode::Inline,
            Some("--gpu" | "--backend=d3d12") => request_gpu = true,
            Some("--backend=cpu") => request_gpu = false,
            Some(arg) if arg.starts_with("--backend=") => return Err("use --backend=cpu or --backend=d3d12".into()),
            Some("--navigation-cache" | "--navigation-cache-read-only") => {
                use jade_markdown::file_cache::CacheMode;
                navigation.mode = if arg == "--navigation-cache" { CacheMode::ReadWrite } else { CacheMode::ReadOnly };
                navigation.directory = Some(PathBuf::from(args.next().ok_or("missing cache directory")?));
            }
            Some("--navigation-font-key") => {
                let key = args.next().and_then(|arg| arg.into_string().ok()).ok_or("missing font environment key")?;
                if key.is_empty() || key.len() > 256 { return Err("invalid font environment key".into()); }
                navigation.font_key = Some(key);
            }
            Some("--at-y") => {
                let y: f32 = args.next().and_then(|arg| arg.into_string().ok()).ok_or("missing layout y")?.parse()?;
                if !(0.0..=1_000_000_000.0).contains(&y) { return Err("invalid layout y".into()); }
                at_y = Some(y);
            }
            Some("--probe-navigation") => probe_navigation = true,
            Some("--probe-navigation-input") => {
                probe_navigation = true;
                probe_navigation_input = true;
            }
            Some("--window-width") => {
                inner_width = args.next().and_then(|arg| arg.into_string().ok()).ok_or("missing window width")?.parse()?;
                if !(480..=4096).contains(&inner_width) { return Err("invalid window width".into()); }
            }
            _ if file.is_none() => file = Some(PathBuf::from(arg)),
            _ => {}
        }
    }
    if smoke && request_gpu && cfg!(feature = "reader-d3d12") {
        return Err("D3D12 verification uses the native --probe-window loop, not --smoke".into());
    }
    if probe_window && smoke {
        return Err("cannot combine the message-loop probe with a synchronous smoke test".into());
    }
    let probe_window = if probe_window {
        let initial = file.as_deref().ok_or("missing Markdown file for window probe")?;
        Some(probe::Script::new(initial, alternate)?)
    } else {
        None
    };
    if probe_navigation && (file.is_none() || at_y.is_none() || smoke || probe_window.is_some()) {
        return Err("navigation probe needs its own file, target y and native loop".into());
    }
    let mut host = Host {
        file,
        navigation,
        probe_navigation,
        probe_navigation_input,
        at_y,
        inner_width,
        smoke,
        probe_first,
        probe_window,
        mode,
        request_gpu,
        #[cfg(feature = "reader-d3d12")]
        gpu_child: None,
        proxy: loop_.create_proxy(),
        accessibility: None,
        accessibility_pending: Arc::default(),
        window: None,
        rendering: None,
        frame: Arc::default(),
        error: None,
        closing: false,
        width: 0,
        resize_deadline: None,
        paint_deadline: None,
    };
    let result = loop_.run_app(&mut host);
    perf::flush();
    result?;
    if let Some(error) = host.error {
        return Err(error.into());
    }
    Ok(())
}

impl Host {
    fn queue_full_resize(&mut self, el: &ActiveEventLoop) {
        let deadline = Instant::now() + Duration::from_millis(180);
        self.resize_deadline = Some(deadline);
        self.update_wait(el);
    }

    fn update_wait(&self, el: &ActiveEventLoop) {
        match self.resize_deadline.into_iter().chain(self.paint_deadline).min() {
            Some(deadline) => el.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }

    fn display_target(&mut self, hwnd: isize, size: winit::dpi::PhysicalSize<u32>) -> Result<Option<super::presenter::Target>, String> {
        if !self.request_gpu {
            return Ok(None);
        }
        if self.mode == RenderMode::Inline {
            return Err("D3D12 requires the render worker".into());
        }
        #[cfg(feature = "reader-d3d12")]
        {
            let child = super::d3d12::window::Target::new(hwnd, size.width, size.height)
                .map_err(|error| format!("cannot create D3D12 display: {error}"))?;
            let handle = child.hwnd();
            self.gpu_child = Some(child);
            let wake = self.proxy.clone();
            Ok(Some(super::presenter::Target {
                hwnd: handle,
                wake: Arc::new(move || { let _ = wake.send_event(Wake::Repaint); }),
            }))
        }
        #[cfg(not(feature = "reader-d3d12"))]
        {
            let _ = (hwnd, size);
            Err("this build has no reader-d3d12 feature".into())
        }
    }

    fn open(&mut self, el: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
        // Explicit trace-only probe window; never show it on the user's desktop.
        let trace_only = std::env::var_os("JADE_READER_TEST_WINDOW_HIDDEN").is_some()
            && perf::start().is_some();
        let visible = !trace_only && !self.smoke && self.probe_window.is_none() && !self.probe_navigation;
        let window = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title("Jade Markdown Reader · Loading…")
                    .with_inner_size(LogicalSize::new(self.inner_width, 680))
                    .with_visible(false),
            )?,
        );
        let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
            return Err("not a Win32 window".into());
        };
        // winit exposes the HWND on the event-loop thread; the worker owns its own DC.
        let hwnd = handle.hwnd.get();
        let size = window.inner_size();
        self.width = size.width;
        self.window = Some(window.clone());
        let probe_uia = trace_only && std::env::var_os("JADE_READER_TEST_WINDOW_UIA").is_some();
        if visible || probe_uia {
            let proxy = self.proxy.clone();
            let window_id = window.id();
            // SAFETY: winit just created this hidden HWND on the main thread.
            // Host::finish removes its provider before releasing this window.
            self.accessibility = Some(unsafe {
                Provider::install(handle.hwnd, move |request| {
                    let _ = proxy.send_event(Wake::Accessibility { window: window_id, request });
                })
            });
        }
        if visible {
            window.set_visible(true);
        }
        let display_target = self.display_target(hwnd, size);
        let repaint = self.proxy.clone();
        let smoke = self.smoke;
        let probe_first = self.probe_first;
        let probe_window = self.probe_window.is_some();
        let probe_navigation = self.probe_navigation;
        let probe_navigation_input = self.probe_navigation_input;
        let navigation = std::mem::take(&mut self.navigation);
        let at_y = self.at_y;
        let probe = (smoke && self.mode == RenderMode::Background)
            .then(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let replied = probe.clone();
        let accessibility_pending = Arc::clone(&self.accessibility_pending);
        let mut rendering = RenderExecutor::with_state(self.mode, move || {
            let setup = perf::start();
            let events = Arc::new(Mutex::new(Vec::new()));
            let state = reader(Arc::clone(&events), accessibility_pending);
            let renderer = Renderer::default().with_event_handler(move |event| {
                if matches!(event, Event::HighlightUpdated { .. }) {
                    let _ = repaint.send_event(Wake::Repaint);
                    return;
                }
                events
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(event.clone());
                if matches!(event, Event::RenderStarted { .. }) {
                    if let Some(flag) = &probe {
                        let (ack, wait) = mpsc::channel();
                        let ok = repaint.send_event(Wake::CheckPump(ack)).is_ok()
                            && wait.recv_timeout(Duration::from_secs(3)).is_ok();
                        flag.store(ok, std::sync::atomic::Ordering::Release);
                    }
                }
            });
            perf::duration("renderer_setup", setup);
            (renderer, state)
        })?;
        let file = self.file.take();
        let wake = self.proxy.clone();
        rendering.submit(move |renderer, state| {
            let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                state.attach(window, hwnd, display_target)?;
                state.retire_gpu_child(&wake);
                state.trace_resources("before_open");
                if let Some(file) = &file {
                    if let Err(err) = state.load(file) {
                        if smoke || probe_window || probe_navigation {
                            return Err(err.into());
                        }
                        state.status = err.to_string();
                    }
                }
                let navigation_wake = wake.clone();
                state.cache = cache::Session::new(navigation, move || {
                    let _ = navigation_wake.send_event(Wake::Navigation);
                })?;
                state.jump.target = at_y;
                state.jump_probe = probe_navigation.then(|| navigation_probe::Probe::new(probe_navigation_input));
                if smoke {
                    if probe_first {
                        state.draw(renderer, false)?;
                        state.verify_first_interaction(renderer)?;
                    }
                    state.draw(renderer, true)?;
                    if probe_first
                        && (!state.layout_final
                            || (state.scroll[1] - state.scroll_bounds()[1]).abs() > 1.0)
                    {
                        return Err("End did not move to the final document boundary".into());
                    }
                } else {
                    state.probe_stage = probe_window.then_some(probe::Stage::First);
                    if state.paint_frame(renderer, &wake)? == Drawn::Presented {
                        state.start_reflow(renderer);
                        let _ = wake.send_event(Wake::ContinueReflow);
                    }
                }
                if replied.is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Acquire)) {
                    return Err("the window message pump did not reply during layout".into());
                }
                Ok(())
            })()
            .map_err(|error| error.to_string());
            if smoke || result.is_err() {
                let _ = wake.send_event(Wake::Finished(result));
            }
        })?;
        self.rendering = Some(rendering);
        Ok(())
    }

    fn schedule(&mut self, event: Option<WindowEvent>, reflow: bool) -> std::io::Result<()> {
        self.queue_frame(event, reflow, true)
    }

    fn queue_frame(
        &mut self,
        event: Option<WindowEvent>,
        reflow: bool,
        paint: bool,
    ) -> std::io::Result<()> {
        let Some(rendering) = self.rendering.as_mut() else {
            return Ok(());
        };
        {
            let mut frame = self.frame.lock().unwrap();
            frame.reflow |= reflow;
            frame.paint |= paint;
            if let Some(event) = event {
                let previous = frame.input.last().map(|(event, _)| event);
                match (&event, previous) {
                    (WindowEvent::CursorMoved { .. }, Some(WindowEvent::CursorMoved { .. })) => {
                        frame.input.pop();
                    }
                    _ => {}
                }
                frame.input.push((event, Instant::now()));
            }
            if frame.queued {
                return Ok(());
            }
            frame.queued = true;
        }
        let frame = Arc::clone(&self.frame);
        let wake = self.proxy.clone();
        let probe_window = self.probe_window.is_some();
        rendering.submit(move |renderer, state| {
            let (input, accessibility, reflow, paint) = {
                let mut frame = frame.lock().unwrap();
                frame.queued = false;
                (
                    std::mem::take(&mut frame.input),
                    std::mem::take(&mut frame.accessibility),
                    std::mem::take(&mut frame.reflow),
                    std::mem::take(&mut frame.paint),
                )
            };
            let had_layout = state.layout.is_some() || state.reflow.is_some();
            let input_at = input.first().map(|(_, at)| *at);
            for (event, at) in input {
                state.input(event, at);
            }
            for request in accessibility {
                state.accessibility_event(request);
            }
            let must_restart = had_layout && state.layout.is_none() && state.reflow.is_none();
            let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                let new_hot_view = state.poll_navigation_cache()
                    .is_some_and(|index| state.accept_navigation_hint(renderer, index));
                if let Some(at) = input_at {
                    state.pending_input.get_or_insert(at);
                    if probe_window && state.probe_stage != Some(probe::Stage::First) {
                        state.probe_stage = Some(probe::Stage::Input);
                    }
                }
                let first = !state.first_painted;
                if paint || new_hot_view {
                    state.paint_frame(renderer, &wake)?;
                }
                if (first && state.first_painted) || reflow || must_restart {
                    state.start_reflow(renderer);
                }
                let queued_input = {
                    let queued = frame.lock().unwrap();
                    !queued.input.is_empty() || !queued.accessibility.is_empty()
                };
                if state.first_painted && !queued_input {
                    let more = state.advance_reflow(renderer);
                    if state.fresh_layout || state.jump_ready_to_draw() || (more && state.should_paint_progress()) {
                        if !more && probe_window {
                            state.probe_stage.get_or_insert(probe::Stage::Index);
                        }
                        state.paint_frame(renderer, &wake)?;
                    }
                    if more {
                        let _ = wake.send_event(Wake::ContinueReflow);
                    }
                }
                if let Some(mut probe) = state.jump_probe.take() {
                    match probe.check(state)? {
                        navigation_probe::Next::Done => {
                            let _ = wake.send_event(Wake::Finished(Ok(())));
                        }
                        next => {
                            let event = match next {
                                navigation_probe::Next::Paint => Some(Wake::Repaint),
                                navigation_probe::Next::Resize => Some(Wake::NavigationProbeResize),
                                _ => None,
                            };
                            if let Some(event) = event { let _ = wake.send_event(event); }
                            state.jump_probe = Some(probe);
                        }
                    }
                }
                Ok(())
            })();
            if let Err(err) = result {
                let _ = wake.send_event(Wake::Finished(Err(err.to_string())));
            }
        })
    }

    fn finish(&mut self, el: &ActiveEventLoop, result: Result<(), String>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.error = result.err();
        drop(self.accessibility.take());
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
        perf::record("close_requested", format_args!("closing"));
        el.set_control_flow(ControlFlow::Wait);
        let Some(rendering) = self.rendering.take() else {
            el.exit();
            return;
        };
        let wake = self.proxy.clone();
        if let Err(error) = rendering.shutdown(move || {
            perf::record("renderer_stopped", format_args!("resources dropped"));
            let _ = wake.send_event(Wake::RenderStopped);
        }) {
            self.error.get_or_insert_with(|| error.to_string());
            el.exit();
        }
    }
}

impl ApplicationHandler<Wake> for Host {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(err) = self.open(el) {
                self.finish(el, Err(err.to_string()));
            }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: Wake) {
        if self.closing && !matches!(event, Wake::RenderStopped) {
            return;
        }
        match event {
            Wake::RenderStopped => {
                #[cfg(feature = "reader-d3d12")]
                drop(self.gpu_child.take());
                el.exit();
            }
            Wake::NavigationProbeResize => {
                if let Some(window) = &self.window {
                    let _ = window.request_inner_size(LogicalSize::new(self.inner_width + 144, 680));
                }
            }
            Wake::ContinueReflow | Wake::Navigation => {
                if let Err(err) = self.queue_frame(None, false, false) {
                    self.finish(el, Err(err.to_string()));
                }
            }
            Wake::Repaint => {
                if let Err(err) = self.schedule(None, false) {
                    self.finish(el, Err(err.to_string()));
                }
            }
            Wake::RetryPaint => {
                self.paint_deadline.get_or_insert_with(|| Instant::now() + Duration::from_millis(8));
                self.update_wait(el);
            }
            Wake::ShowGpuChild => {
                #[cfg(feature = "reader-d3d12")]
                if let Some(child) = &self.gpu_child {
                    child.show();
                }
            }
            Wake::RetireGpuChild => {
                #[cfg(feature = "reader-d3d12")]
                if self.gpu_child.take().is_some() {
                    if let Err(error) = self.schedule(None, false) {
                        self.finish(el, Err(error.to_string()));
                    }
                }
            }
            Wake::Accessibility { window, request } => {
                if self.window.as_ref().is_some_and(|current| current.id() == window) {
                    {
                        let mut frame = self.frame.lock().unwrap();
                        if matches!(&request, Request::Initialize) {
                            frame.accessibility.clear();
                        }
                        if frame.accessibility.len() < 32 {
                            frame.accessibility.push(request);
                        }
                    }
                    if let Err(error) = self.schedule(None, false) {
                        self.finish(el, Err(error.to_string()));
                    }
                }
            }
            Wake::AccessibilityFrame => {
                if let (Some(provider), Some(update)) =
                    (&mut self.accessibility, self.accessibility_pending.take_frame())
                {
                    provider.submit_frame(update);
                }
            }
            Wake::Finished(result) => self.finish(el, result),
            Wake::CheckPump(ack) => {
                let _ = ack.send(());
            }
            Wake::Probe(observation) => {
                if let Some(probe) = &mut self.probe_window {
                    let result = probe.advance(observation);
                    match result {
                        Ok(probe::Next::Wait) => {}
                        Ok(probe::Next::Input(event)) => {
                            if let Err(error) = self.schedule(Some(event), false) {
                                self.finish(el, Err(error.to_string()));
                            }
                        }
                        Ok(probe::Next::Done) => self.finish(el, Ok(())),
                        Err(error) => {
                            perf::record("probe_failed", format_args!("{error}"));
                            self.finish(el, Err(error));
                        }
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.closing {
            return;
        }
        let now = Instant::now();
        let paint = self.paint_deadline.is_some_and(|at| now >= at);
        let resize = self.resize_deadline.is_some_and(|at| now >= at);
        if !paint && !resize {
            return;
        }
        if paint {
            self.paint_deadline = None;
        }
        let reflow = resize && !self.window.as_deref().is_some_and(native_move_or_size);
        if resize {
            self.resize_deadline = (!reflow).then_some(now + Duration::from_millis(180));
        }
        self.update_wait(el);
        if self.width > 0 && (paint || reflow) {
            if let Err(err) = self.schedule(None, reflow) {
                self.finish(el, Err(err.to_string()));
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.closing || self.smoke || self.window.as_ref().is_none_or(|window| window.id() != id) {
            return;
        }
        let result = match event {
            WindowEvent::CloseRequested => {
                self.finish(el, Ok(()));
                return;
            }
            WindowEvent::RedrawRequested | WindowEvent::Occluded(false) => self.schedule(None, false),
            WindowEvent::Resized(size) => {
                #[cfg(feature = "reader-d3d12")]
                if let Some(child) = &self.gpu_child {
                    child.resize(size.width, size.height);
                }
                super::perf::record("size", format_args!("{}x{}", size.width, size.height));
                if size.width != self.width {
                    self.width = size.width;
                    self.queue_full_resize(el);
                }
                self.schedule(None, false)
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.queue_full_resize(el);
                self.schedule(None, false)
            }
            WindowEvent::Focused(_)
            | WindowEvent::ModifiersChanged(_)
            | WindowEvent::Ime(Ime::Commit(_))
            | WindowEvent::DroppedFile(_)
            | WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::MouseInput {
                button: MouseButton::Left,
                ..
            }
            | WindowEvent::KeyboardInput {
                event:
                    winit::event::KeyEvent {
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => self.schedule(Some(event), false),
            _ => return,
        };
        if let Err(err) = result {
            self.finish(el, Err(err.to_string()));
        }
    }
}

impl Reader {
    fn retire_gpu_child(&mut self, wake: &EventLoopProxy<Wake>) {
        let Some(native) = &mut self.native else { return };
        if native.buffer.take_retired_child() {
            let _ = wake.send_event(Wake::RetireGpuChild);
        }
        if native.buffer.take_ready_child() {
            self.trace_resources("gpu_handoff");
            let _ = wake.send_event(Wake::ShowGpuChild);
        }
    }

    fn paint_frame(&mut self, renderer: &Renderer, wake: &EventLoopProxy<Wake>) -> Result<Drawn, Box<dyn std::error::Error>> {
        let frame = self.draw(renderer, false)?;
        self.retire_gpu_child(wake);
        match frame {
            Drawn::Presented => {
                if !std::mem::replace(&mut self.first_painted, true) {
                    self.trace_resources("first_present");
                }
                if let Some(at) = self.pending_input.take() {
                    perf::duration("input_to_submit", Some(at));
                }
                if let Some(stage) = self.probe_stage.take() {
                    let _ = wake.send_event(Wake::Probe(self.observe(stage)));
                }
                if let Some(update) = self.accessibility_frame() {
                    if self.accessibility.send(update) {
                        let _ = wake.send_event(Wake::AccessibilityFrame);
                    }
                }
                #[cfg(feature = "syntax")]
                self.warm_nearby_highlights();
            }
            Drawn::Deferred => {
                let _ = wake.send_event(Wake::RetryPaint);
            }
            Drawn::Idle => {}
        }
        Ok(frame)
    }
}

// Windows motion is painted continuously. The rest-of-document geometry is not
// rebuilt on an intermediate width inside the native move/size message loop.
fn native_move_or_size(window: &Window) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO, GUI_INMOVESIZE,
    };
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return false;
    };
    unsafe {
        let thread = GetWindowThreadProcessId(raw.hwnd.get() as _, std::ptr::null_mut());
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        thread != 0 && GetGUIThreadInfo(thread, &mut info) != 0 && info.flags & GUI_INMOVESIZE != 0
    }
}
