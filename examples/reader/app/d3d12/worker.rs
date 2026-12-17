//! Keep Ganesh and its DXGI objects on a single thread, including first use and destruction.
use super::{proof::Proof, Gpu};
use crate::reader::{perf, presenter::Drawn};
use skia_safe::{Canvas, Picture, PictureRecorder, Rect};
use std::{
    io,
    sync::{mpsc, Arc},
    thread::{self, JoinHandle},
};

type Job = Box<dyn FnOnce(&mut Gpu) + Send>;
type ResultRx<T> = mpsc::Receiver<io::Result<T>>;

pub(crate) struct Target {
    pub hwnd: isize,
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

pub(crate) struct Worker {
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Worker {
    fn start(target: Target, size: (u32, u32)) -> io::Result<(Self, ResultRx<()>)> {
        let (jobs, pending) = mpsc::channel::<Job>();
        let (ready, initialized) = mpsc::channel();
        let wake = Arc::clone(&target.wake);
        let gpu_thread = thread::Builder::new()
            .name("jade-d3d12".into())
            .spawn(move || match Gpu::new(target.hwnd, size) {
                Ok(mut gpu) => {
                    if ready.send(Ok(())).is_ok() {
                        (target.wake)();
                        for job in pending {
                            job(&mut gpu);
                        }
                    }
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                    (target.wake)();
                }
            })?;
        Ok((
            Self {
                jobs: Some(jobs),
                thread: Some(gpu_thread),
                wake,
            },
            initialized,
        ))
    }

    pub(crate) fn call<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Gpu) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        self.queue(job, None)?.recv().map_err(disconnected)?
    }

    fn queue<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Gpu) -> io::Result<T> + Send + 'static,
        notify: Option<fn(&io::Result<T>) -> bool>,
    ) -> io::Result<ResultRx<T>> {
        let (done, result) = mpsc::channel();
        let wake = notify.map(|check| (check, Arc::clone(&self.wake)));
        self.jobs
            .as_ref()
            .ok_or_else(|| disconnected(()))?
            .send(Box::new(move |gpu| {
                let outcome = job(gpu);
                let signal = wake.filter(|(check, _)| check(&outcome));
                if done.send(outcome).is_ok() {
                    if let Some((_, wake)) = signal {
                        wake();
                    }
                }
            }))
            .map_err(disconnected)?;
        Ok(result)
    }

    pub(crate) fn paint(&self, scene: Picture, proof: Option<Proof>) -> io::Result<Drawn> {
        self.call(move |gpu| {
            gpu.paint(
                |canvas| {
                    canvas.draw_picture(&scene, None, None);
                },
                proof,
            )
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // The Reader drains this from its render worker, not its message loop.
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn disconnected(_: impl Sized) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "D3D12 worker disconnected")
}

pub(crate) fn record(size: (u32, u32), draw: impl FnOnce(&Canvas)) -> io::Result<Picture> {
    let start = perf::start();
    let mut recorder = PictureRecorder::new();
    draw(recorder.begin_recording(Rect::from_wh(size.0 as f32, size.1 as f32), false));
    let picture = recorder
        .finish_recording_as_picture(None)
        .ok_or_else(|| io::Error::other("could not record document frame"))?;
    perf::duration("d3d12_record", start);
    Ok(picture)
}

// Only the frame still on the CPU presenter can be used to reveal the GPU child.
pub(crate) enum Upgrade {
    Start(Target),
    Starting(Worker, ResultRx<()>),
    Ready(Worker),
    Drawing(Worker, ResultRx<Drawn>, u64, (u32, u32)),
}

pub(crate) enum Progress {
    Waiting(Upgrade),
    Active(Worker),
}

impl Upgrade {
    pub(crate) fn poll(self, serial: u64, current_size: (u32, u32)) -> io::Result<Progress> {
        use mpsc::TryRecvError::{Disconnected, Empty};
        let waiting = match self {
            Self::Starting(worker, initialized) => match initialized.try_recv() {
                Ok(result) => {
                    result?;
                    Self::Ready(worker)
                }
                Err(Empty) => Self::Starting(worker, initialized),
                Err(Disconnected) => return Err(disconnected(())),
            },
            Self::Drawing(worker, finished, started, size) => match finished.try_recv() {
                Ok(result) => {
                    let result = result?;
                    if same_display_frame((serial, current_size), (started, size), result) {
                        return Ok(Progress::Active(worker));
                    }
                    Self::Ready(worker)
                }
                Err(Empty) => Self::Drawing(worker, finished, started, size),
                Err(Disconnected) => return Err(disconnected(())),
            },
            other => other,
        };
        Ok(Progress::Waiting(waiting))
    }

    pub(crate) fn wants_picture(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    pub(crate) fn after_cpu(
        self,
        size: (u32, u32),
        serial: u64,
        picture: Option<Picture>,
    ) -> io::Result<Self> {
        Ok(match self {
            Self::Start(target) => {
                let (worker, initialized) = Worker::start(target, size)?;
                Self::Starting(worker, initialized)
            }
            Self::Ready(worker) => {
                let scene = picture.ok_or_else(|| io::Error::other("missing first GPU scene"))?;
                let finished = worker.queue(
                    move |gpu| {
                        if !gpu.prepare(size)? {
                            return Ok(Drawn::Deferred);
                        }
                        gpu.paint(
                            |canvas| {
                                canvas.draw_picture(&scene, None, None);
                            },
                            None,
                        )
                    },
                    Some(|result| !matches!(result, Ok(Drawn::Idle | Drawn::Deferred))),
                )?;
                Self::Drawing(worker, finished, serial, size)
            }
            other => other,
        })
    }
}

fn same_display_frame(cpu: (u64, (u32, u32)), gpu: (u64, (u32, u32)), result: Drawn) -> bool {
    cpu == gpu && result == Drawn::Presented
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_must_match_the_last_cpu_frame_before_handoff() {
        let ready = (17, (992, 680));
        assert!(same_display_frame(ready, ready, Drawn::Presented));
        assert!(!same_display_frame(ready, (16, ready.1), Drawn::Presented));
        assert!(!same_display_frame(
            ready,
            (17, (3840, 2160)),
            Drawn::Presented
        ));
        assert!(!same_display_frame(ready, ready, Drawn::Deferred));
        assert!(!same_display_frame(ready, ready, Drawn::Idle));
    }
}
