//! Keep native event delivery responsive and coalesce redraws on the renderer worker.
use super::{cache, options, view::Reader};
use jade_markdown::{Event, RenderExecutor, RenderMode, Renderer};
#[cfg(feature = "linux-accessibility")]
use jade_markdown::accessibility::linux::{
    Bridge, Command as AccessibilityCommand, Demand, Dispatch, Frame as AccessibilityFrame,
    NativeEvent, Navigation,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

enum Wake {
    Continue,
    Draw,
    ReflowAt(Instant),
    #[cfg(feature = "linux-accessibility")]
    Accessibility(NativeEvent),
    #[cfg(feature = "linux-accessibility")]
    AccessibilityFrame(AccessibilityFrame),
    Failed(String),
    Stopped,
}

pub(super) enum Input {
    Move(PhysicalPosition<f64>),
    Button(bool),
    Scroll(f32),
    Page(f32),
    Zoom(f32),
    Open(PathBuf),
    #[cfg(feature = "linux-accessibility")]
    AccessibilityDemand(Option<Demand>),
    #[cfg(feature = "linux-accessibility")]
    AccessibilityCommand(AccessibilityCommand),
    Cancel,
}

#[derive(Default)]
struct Frame {
    input: Vec<Input>,
    draw: bool,
    queued: bool,
}

struct Host {
    file: Option<PathBuf>,
    cache: cache::Options,
    at_y: Option<f32>,
    mode: RenderMode,
    window: Option<Arc<Window>>,
    worker: Option<RenderExecutor<Result<Reader, String>>>,
    proxy: EventLoopProxy<Wake>,
    frame: Arc<Mutex<Frame>>,
    control: bool,
    #[cfg(feature = "linux-accessibility")]
    accessibility: Option<Bridge>,
    #[cfg(feature = "linux-accessibility")]
    accessibility_requested: bool,
    #[cfg(feature = "linux-accessibility")]
    alt: bool,
    #[cfg(feature = "linux-accessibility")]
    shift: bool,
    closing: bool,
    reflow_at: Option<Instant>,
    error: Option<String>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = options::Options::parse(std::env::args_os().skip(1))?;
    if config.help {
        println!("{}", options::HELP);
        return Ok(());
    }
    if std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty()) {
        return Err("Linux reader needs an X11 display (or XWayland). Use jade-render for headless PNG/SVG rendering.".into());
    }
    let el = EventLoop::<Wake>::with_user_event().build()?;
    let mut host = Host {
        file: config.file,
        cache: config.cache,
        at_y: config.at_y,
        mode: config.renderer,
        window: None,
        worker: None,
        proxy: el.create_proxy(),
        frame: Arc::default(),
        control: false,
        #[cfg(feature = "linux-accessibility")]
        accessibility: None,
        #[cfg(feature = "linux-accessibility")]
        accessibility_requested: config.accessibility,
        #[cfg(feature = "linux-accessibility")]
        alt: false,
        #[cfg(feature = "linux-accessibility")]
        shift: false,
        closing: false,
        reflow_at: None,
        error: None,
    };
    el.run_app(&mut host)?;
    host.error.map_or(Ok(()), |error| Err(error.into()))
}

impl Host {
    fn open(&mut self, el: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
        let window = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title("JadeMarkdown")
                    .with_visible(!cfg!(feature = "linux-accessibility"))
                    .with_inner_size(LogicalSize::new(900, 680)),
            )?,
        );
        let native = window.clone();
        let repaint = self.proxy.clone();
        let initial = self.file.take();
        let cache = std::mem::take(&mut self.cache);
        let at_y = self.at_y.take();
        let cache_ready = self.proxy.clone();
        self.worker = Some(RenderExecutor::with_state(self.mode, move || {
            let renderer = Renderer::default().with_event_handler(move |event| {
                if matches!(event, Event::HighlightUpdated { .. }) {
                    let _ = repaint.send_event(Wake::Draw);
                }
            });
            let ready = move || {
                let _ = cache_ready.send_event(Wake::Draw);
            };
            (renderer, Reader::new(native, initial, cache, at_y, ready))
        })?);
        #[cfg(feature = "linux-accessibility")]
        {
            let wake = self.proxy.clone();
            let mut bridge = Bridge::new(self.accessibility_requested, move |event| {
                let _ = wake.send_event(Wake::Accessibility(event));
            });
            update_accessibility_bounds(&window, &mut bridge);
            self.accessibility = Some(bridge);
            window.set_visible(true);
        }
        self.window = Some(window);
        self.enqueue(None, true)?;
        Ok(())
    }

    fn enqueue(&mut self, input: Option<Input>, draw: bool) -> std::io::Result<()> {
        let (Some(worker), Some(window)) = (&mut self.worker, &self.window) else {
            return Ok(());
        };
        {
            let mut frame = self.frame.lock().unwrap();
            if let Some(input) = input {
                if matches!(
                    (&input, frame.input.last()),
                    (Input::Move(_), Some(Input::Move(_)))
                ) {
                    frame.input.pop();
                }
                frame.input.push(input);
            }
            frame.draw |= draw;
            if frame.queued {
                return Ok(());
            }
            frame.queued = true;
        }
        let frame = self.frame.clone();
        let wake = self.proxy.clone();
        let window = window.clone();
        worker.submit(move |renderer, state| {
            let frame = std::mem::take(&mut *frame.lock().unwrap());
            let result = (|| {
                let state = state.as_mut().map_err(|error| error.clone())?;
                if frame.draw {
                    state.draw(
                        renderer,
                        window.inner_size(),
                        window.scale_factor() as f32,
                        frame.input,
                    )?;
                    #[cfg(feature = "linux-accessibility")]
                    if let Some(snapshot) = state.take_accessibility_frame() {
                        let _ = wake.send_event(Wake::AccessibilityFrame(snapshot));
                    }
                }
                let (more, redraw) = state.advance(renderer);
                if redraw {
                    let _ = wake.send_event(Wake::Draw);
                } else if more {
                    let _ = wake.send_event(Wake::Continue);
                }
                if let Some(at) = state.reflow_at() {
                    let _ = wake.send_event(Wake::ReflowAt(at));
                }
                Ok::<_, String>(())
            })();
            if let Err(error) = result {
                let _ = wake.send_event(Wake::Failed(error));
            }
        })
    }

    fn close(&mut self, el: &ActiveEventLoop, error: Option<String>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.error = error;
        #[cfg(feature = "linux-accessibility")]
        { self.accessibility = None; }
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
        let wake = self.proxy.clone();
        if let Some(worker) = self.worker.take() {
            if worker
                .shutdown(move || {
                    let _ = wake.send_event(Wake::Stopped);
                })
                .is_ok()
            {
                return;
            }
        }
        el.exit();
    }
}

impl ApplicationHandler<Wake> for Host {
    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. })
            && self.reflow_at.is_some_and(|at| at <= Instant::now())
        {
            self.reflow_at = None;
            el.set_control_flow(ControlFlow::Wait);
            if !self.closing {
                if let Err(error) = self.enqueue(None, false) {
                    self.close(el, Some(error.to_string()));
                }
            }
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(error) = self.open(el) {
                self.close(el, Some(error.to_string()));
            }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: Wake) {
        if matches!(event, Wake::Stopped) {
            el.exit();
        } else if !self.closing {
            let result = match event {
                #[cfg(feature = "linux-accessibility")]
                Wake::Accessibility(event) => {
                    let command = self.accessibility.as_mut().and_then(|bridge| bridge.handle_event(event));
                    match command {
                        Some(Dispatch::SetDemand(demand)) => self.enqueue(Some(Input::AccessibilityDemand(demand)), true),
                        Some(Dispatch::Command(command)) => self.enqueue(Some(Input::AccessibilityCommand(command)), true),
                        None => Ok(()),
                    }
                }
                #[cfg(feature = "linux-accessibility")]
                Wake::AccessibilityFrame(snapshot) => {
                    if let Some(bridge) = &mut self.accessibility {
                        bridge.publish(snapshot);
                    }
                    Ok(())
                }
                Wake::Failed(error) => {
                    self.close(el, Some(error));
                    return;
                }
                Wake::Draw => self.enqueue(None, true),
                Wake::Continue => self.enqueue(None, false),
                Wake::ReflowAt(at) => {
                    self.reflow_at = Some(at);
                    el.set_control_flow(ControlFlow::WaitUntil(at));
                    Ok(())
                }
                Wake::Stopped => unreachable!(),
            };
            if let Err(error) = result {
                self.close(el, Some(error.to_string()));
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.closing || self.window.as_ref().is_none_or(|window| window.id() != id) {
            return;
        }
        #[cfg(feature = "linux-accessibility")]
        if let (Some(window), Some(bridge)) = (&self.window, &mut self.accessibility) {
            match &event {
                WindowEvent::Focused(focused) => bridge.window_focused(*focused),
                WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    update_accessibility_bounds(window, bridge);
                }
                _ => {}
            }
        }
        let input = match event {
            WindowEvent::CloseRequested => {
                self.close(el, None);
                return;
            }
            WindowEvent::RedrawRequested
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Occluded(false) => None,
            WindowEvent::Focused(false) => {
                self.control = false;
                #[cfg(feature = "linux-accessibility")]
                {
                    self.alt = false;
                    self.shift = false;
                }
                Some(Input::Cancel)
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.control = modifiers.state().control_key();
                #[cfg(feature = "linux-accessibility")]
                {
                    self.alt = modifiers.state().alt_key();
                    self.shift = modifiers.state().shift_key();
                }
                return;
            }
            WindowEvent::DroppedFile(path) => Some(Input::Open(path)),
            WindowEvent::CursorMoved { position, .. } => Some(Input::Move(position)),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => Some(Input::Button(state.is_pressed())),
            WindowEvent::MouseWheel { delta, .. } => Some(match delta {
                MouseScrollDelta::LineDelta(_, y) => Input::Scroll(-y * 44.0),
                MouseScrollDelta::PixelDelta(delta) => Input::Scroll(-delta.y as f32),
            }),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                Some(match event.logical_key.as_ref() {
                    #[cfg(feature = "linux-accessibility")]
                    Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp)
                        if self.alt && !self.control
                            && self.accessibility.as_ref().is_some_and(Bridge::content_enabled) =>
                    {
                        let forward = matches!(event.logical_key.as_ref(), Key::Named(NamedKey::ArrowDown));
                        let direction = match (forward, self.shift) {
                            (true, false) => Navigation::Next,
                            (false, false) => Navigation::Previous,
                            (true, true) => Navigation::NextHeading,
                            (false, true) => Navigation::PreviousHeading,
                        };
                        Input::AccessibilityCommand(AccessibilityCommand::Navigate(direction))
                    }
                    Key::Named(NamedKey::PageDown) => Input::Page(0.88),
                    Key::Named(NamedKey::PageUp) => Input::Page(-0.88),
                    Key::Named(NamedKey::ArrowDown) => Input::Scroll(44.0),
                    Key::Named(NamedKey::ArrowUp) => Input::Scroll(-44.0),
                    Key::Named(NamedKey::Escape) => Input::Cancel,
                    Key::Character("+" | "=") if self.control => Input::Zoom(0.10),
                    Key::Character("-") if self.control => Input::Zoom(-0.10),
                    Key::Character("0") if self.control => Input::Zoom(0.0),
                    _ => return,
                })
            }
            _ => return,
        };
        if let Err(error) = self.enqueue(input, true) {
            self.close(el, Some(error.to_string()));
        }
    }
}

#[cfg(feature = "linux-accessibility")]
fn update_accessibility_bounds(window: &Window, bridge: &mut Bridge) {
    use winit::dpi::PhysicalSize;
    let rect = |position: PhysicalPosition<i32>, size: PhysicalSize<u32>| {
        let (x, y) = (f64::from(position.x), f64::from(position.y));
        [x, y, x + f64::from(size.width), y + f64::from(size.height)]
    };
    if let (Ok(outer), Ok(inner)) = (window.outer_position(), window.inner_position()) {
        bridge.window_bounds(rect(outer, window.outer_size()), rect(inner, window.inner_size()));
    }
}
