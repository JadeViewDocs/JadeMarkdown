//! Own Skia state on one thread; only commands and owned results cross the queue.
use super::Renderer;
use crate::{FontConfig, FontConfigError};
use std::{
    io, mem,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};

/// Select where submitted renderer work runs. Background is the default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RenderMode {
    #[default]
    Background,
    Inline,
}

type Job<S> = Box<dyn FnOnce(&mut Renderer, &mut S) + Send>;

enum Command<S> {
    Work(Job<S>),
    Finish(Box<dyn FnOnce() + Send>),
}

enum Execution<S> {
    Background {
        queue: mpsc::Sender<Command<S>>,
        stopping: Arc<AtomicBool>,
    },
    Inline {
        renderer: Renderer,
        state: S,
    },
    Taken,
}

/// A serial renderer queue. Create and use layouts inside its jobs; never move
/// Skia paragraph objects between threads. Dropping it skips pending jobs but
/// does not wait for the currently running job to finish.
pub struct RenderExecutor<S = ()> {
    execution: Execution<S>,
}

impl RenderExecutor<()> {
    pub fn new() -> io::Result<Self> {
        Self::with_mode(RenderMode::default())
    }

    pub fn with_mode(mode: RenderMode) -> io::Result<Self> {
        Self::with_state(mode, || (Renderer::default(), ()))
    }
}

impl<S: 'static> RenderExecutor<S> {
    /// Set up a renderer and persistent render state on the selected thread.
    /// The initializer crosses threads, but the state it creates does not.
    pub fn with_state(
        mode: RenderMode,
        init: impl FnOnce() -> (Renderer, S) + Send + 'static,
    ) -> io::Result<Self> {
        let execution = match mode {
            RenderMode::Inline => {
                let (renderer, state) = init();
                Execution::Inline { renderer, state }
            }
            RenderMode::Background => {
                let (queue, jobs) = mpsc::channel::<Command<S>>();
                let stopping = Arc::new(AtomicBool::new(false));
                let stopped = Arc::clone(&stopping);
                thread::Builder::new()
                    .name("jade-markdown-render".into())
                    .spawn(move || {
                        let mut owned = (!stopped.load(Ordering::Acquire)).then(init);
                        for command in jobs {
                            match command {
                                Command::Work(job) if !stopped.load(Ordering::Acquire) => {
                                    if let Some((renderer, state)) = &mut owned {
                                        job(renderer, state);
                                    }
                                }
                                Command::Finish(done) => {
                                    // The host can now destroy its window or exit the process.
                                    drop(owned.take());
                                    done();
                                    return;
                                }
                                Command::Work(_) => {}
                            }
                        }
                    })?;
                Execution::Background { queue, stopping }
            }
        };
        Ok(Self { execution })
    }

    /// Queue work without waiting in background mode. Keep host-side callbacks
    /// short, and marshal their UI updates to the host's event loop.
    pub fn submit(
        &mut self,
        job: impl FnOnce(&Renderer, &mut S) + Send + 'static,
    ) -> io::Result<()> {
        self.enqueue(move |renderer, state| job(renderer, state))
    }

    /// Replace fonts on the render owner. Pass None to restore legacy theme
    /// fonts. Poll the receiver for the result, then start a fresh layout on
    /// this executor. Earlier layouts keep their font collection.
    pub fn configure_fonts(
        &mut self,
        config: Option<FontConfig>,
    ) -> io::Result<mpsc::Receiver<Result<(), FontConfigError>>> {
        let (send, receive) = mpsc::channel();
        self.enqueue(move |renderer, _| {
            let result = match config.as_ref() {
                Some(config) => renderer.set_font_config(config),
                None => {
                    renderer.clear_font_config();
                    Ok(())
                }
            };
            let _ = send.send(result);
        })?;
        Ok(receive)
    }

    fn enqueue(
        &mut self,
        job: impl FnOnce(&mut Renderer, &mut S) + Send + 'static,
    ) -> io::Result<()> {
        match &mut self.execution {
            Execution::Background { queue, .. } => {
                queue.send(Command::Work(Box::new(job))).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "Markdown render thread stopped")
                })
            }
            Execution::Inline { renderer, state } => {
                job(renderer, state);
                Ok(())
            }
            Execution::Taken => Err(io::Error::other("Markdown render executor is closing")),
        }
    }

    /// Discard queued work and notify after the in-flight job and render state
    /// are destroyed. In background mode this never blocks the caller.
    pub fn shutdown(mut self, done: impl FnOnce() + Send + 'static) -> io::Result<()> {
        match mem::replace(&mut self.execution, Execution::Taken) {
            Execution::Background { queue, stopping } => {
                stopping.store(true, Ordering::Release);
                queue.send(Command::Finish(Box::new(done))).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "Markdown render thread stopped")
                })
            }
            Execution::Inline { renderer, state } => {
                drop(state);
                drop(renderer);
                done();
                Ok(())
            }
            Execution::Taken => unreachable!(),
        }
    }

    /// Return a receiver for owned results. Poll it instead of blocking the UI.
    pub fn request<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&Renderer, &mut S) -> T + Send + 'static,
    ) -> io::Result<mpsc::Receiver<T>> {
        let (send, receive) = mpsc::channel();
        self.submit(move |renderer, state| {
            let _ = send.send(job(renderer, state));
        })?;
        Ok(receive)
    }
}

impl<S> Drop for RenderExecutor<S> {
    fn drop(&mut self) {
        if let Execution::Background { stopping, .. } = &self.execution {
            stopping.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layout, ReaderDocument, Theme};
    use std::{rc::Rc, time::Duration};

    #[test]
    fn configuring_fonts_is_serial_and_keeps_render_owner() {
        for mode in [RenderMode::Inline, RenderMode::Background] {
            let mut queue = RenderExecutor::with_mode(mode).unwrap();
            let status = queue
                .configure_fonts(Some(FontConfig {
                    locale: Some("zh-Hant".into()),
                    system_font_revision: Some("font-test".into()),
                    ..FontConfig::default()
                }))
                .unwrap();
            status
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            let current = queue
                .request(|renderer, _| renderer.font_cache_fingerprint())
                .unwrap();
            assert!(current
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .is_some());
            let status = queue
                .configure_fonts(Some(FontConfig {
                    locale: Some("not_a_bcp47_tag".into()),
                    ..FontConfig::default()
                }))
                .unwrap();
            assert!(status
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .is_err());
            let current = queue
                .request(|renderer, _| renderer.has_font_config())
                .unwrap();
            assert!(current.recv_timeout(Duration::from_secs(15)).unwrap());
            queue
                .configure_fonts(None)
                .unwrap()
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            let current = queue
                .request(|renderer, _| renderer.has_font_config())
                .unwrap();
            assert!(!current.recv_timeout(Duration::from_secs(15)).unwrap());
        }
    }

    #[test]
    fn default_runs_off_thread_and_keeps_skia_layout_on_that_thread() {
        let caller = thread::current().id();
        let mut queue = RenderExecutor::with_state(RenderMode::default(), || {
            (
                Renderer::default(),
                (Rc::new(thread::current().id()), None::<Layout>),
            )
        })
        .unwrap();
        let (release, blocked) = mpsc::channel();
        queue
            .submit(move |renderer, state| {
                blocked.recv_timeout(Duration::from_secs(15)).unwrap();
                state.1 = Some(renderer.layout_reader(
                    &ReaderDocument::parse("# Threaded Markdown"),
                    None,
                    600.,
                    &Theme::dark(),
                ));
            })
            .unwrap();
        let result = queue
            .request(move |_, (owner, layout)| {
                assert_ne!(caller, **owner);
                assert_eq!(thread::current().id(), **owner);
                layout.as_ref().unwrap().size()[1]
            })
            .unwrap();
        assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).unwrap();
        assert!(result.recv_timeout(Duration::from_secs(15)).unwrap() > 0.);
    }

    #[test]
    fn shutdown_is_nonblocking_discards_pending_work_and_notifies_after_drop() {
        struct DropMark(Arc<AtomicBool>);
        impl Drop for DropMark {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let done = Arc::new(AtomicBool::new(false));
        let state = DropMark(Arc::clone(&done));
        let mut queue = RenderExecutor::with_state(RenderMode::Background, move || {
            (Renderer::default(), state)
        })
        .unwrap();
        let (started, running) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        queue
            .submit(move |_, _| {
                started.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            })
            .unwrap();
        running.recv_timeout(Duration::from_secs(5)).unwrap();
        queue
            .submit(move |_, _| panic!("pending work ran"))
            .unwrap();
        let (signal, stopped) = mpsc::channel();
        queue
            .shutdown(move || signal.send(done.load(Ordering::Acquire)).unwrap())
            .unwrap();
        assert!(matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).unwrap();
        assert!(stopped.recv_timeout(Duration::from_secs(5)).unwrap());
    }

    #[test]
    fn inline_switch_runs_on_caller() {
        let mut queue = RenderExecutor::with_mode(RenderMode::Inline).unwrap();
        let result = queue.request(|_, _| thread::current().id()).unwrap();
        assert_eq!(result.try_recv().unwrap(), thread::current().id());
    }
}
