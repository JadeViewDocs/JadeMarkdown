//! Hidden Win32 test window using the ordinary winit render and input paths.
use super::{perf, Reader};
use std::path::{Path, PathBuf};
use winit::event::{DeviceId, MouseScrollDelta, TouchPhase, WindowEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    First,
    Input,
    Index,
}

pub(super) struct Observation {
    stage: Stage,
    file: Option<PathBuf>,
    interactive: bool,
    indexing: bool,
    scroll: f32,
}

pub(super) enum Next {
    Wait,
    Input(WindowEvent),
    Done,
}

#[derive(PartialEq, Eq)]
enum Step {
    First,
    Scroll,
    Reject,
    OpenOther,
    WaitOther,
    Reopen,
    Finish,
}

pub(super) struct Script {
    initial: PathBuf,
    alternate: Option<PathBuf>,
    step: Step,
}

impl Script {
    pub(super) fn new(initial: &Path, alternate: Option<PathBuf>) -> std::io::Result<Self> {
        let initial = initial.canonicalize()?;
        let alternate = alternate.map(|path| path.canonicalize()).transpose()?;
        Ok(Self {
            initial,
            alternate,
            step: Step::First,
        })
    }

    pub(super) fn advance(&mut self, view: Observation) -> Result<Next, String> {
        let is_initial = view.file.as_ref() == Some(&self.initial);
        let drop_file = |path| Ok(Next::Input(WindowEvent::DroppedFile(path)));
        match (&self.step, view.stage) {
            (Step::First, Stage::First) => {
                if !is_initial || !view.interactive || !view.indexing {
                    return Err(
                        "first frame must support selection before the index is complete".into(),
                    );
                }
                self.step = Step::Scroll;
                Ok(Next::Input(WindowEvent::MouseWheel {
                    device_id: DeviceId::dummy(),
                    delta: MouseScrollDelta::LineDelta(0.0, -2.0),
                    phase: TouchPhase::Moved,
                }))
            }
            (Step::Scroll, Stage::Input) => {
                if !is_initial || view.scroll <= 0.0 || !view.indexing {
                    return Err("ordinary scroll must work before the index is complete".into());
                }
                perf::record("probe_scrolled", format_args!("y={}", view.scroll));
                if self.alternate.is_some() {
                    self.step = Step::Reject;
                    let missing = self.initial.join("not-a-markdown-file");
                    drop_file(missing)
                } else {
                    self.step = Step::Finish;
                    Ok(Next::Wait)
                }
            }
            (Step::Reject, Stage::Input) => {
                if !is_initial || !view.interactive || view.scroll <= 0.0 {
                    return Err(
                        "failed open must keep the previous document and scroll position".into(),
                    );
                }
                perf::record(
                    "probe_failed_open_kept_document",
                    format_args!("y={}", view.scroll),
                );
                self.step = Step::OpenOther;
                drop_file(self.alternate.clone().unwrap())
            }
            (Step::OpenOther, Stage::Input) => {
                if view.file.as_ref() != self.alternate.as_ref()
                    || !view.interactive
                    || view.scroll != 0.0
                {
                    return Err("alternate document did not replace the previous layout".into());
                }
                perf::record(
                    "probe_other_opened",
                    format_args!("before_index={}", view.indexing),
                );
                self.step = Step::WaitOther;
                Ok(Next::Wait)
            }
            (Step::WaitOther, Stage::Index) => {
                if view.file.as_ref() != self.alternate.as_ref() || view.indexing {
                    return Err("the alternate index did not finish for the right document".into());
                }
                self.step = Step::Reopen;
                drop_file(self.initial.clone())
            }
            (Step::Reopen, Stage::Input) => {
                if !is_initial || !view.interactive || view.scroll != 0.0 {
                    return Err("reopening the original document did not reset its viewport".into());
                }
                perf::record(
                    "probe_reopened",
                    format_args!("before_index={}", view.indexing),
                );
                self.step = Step::Finish;
                Ok(Next::Wait)
            }
            (Step::Finish, Stage::Index) => {
                if !is_initial || !view.interactive || view.indexing {
                    return Err("the final index does not belong to the open document".into());
                }
                perf::record("probe_done", format_args!("normal_loop=true"));
                Ok(Next::Done)
            }
            _ => Ok(Next::Wait),
        }
    }
}

impl Reader {
    pub(super) fn observe(&self, stage: Stage) -> Observation {
        let interactive = self.index_layout().is_some_and(|layout| {
            layout
                .hit([self.theme.margin + 8.0, self.theme.margin + 12.0])
                .and_then(|at| layout.expanded_selection_at(at))
                .is_some()
        });
        Observation {
            stage,
            file: self.file.clone(),
            interactive,
            indexing: !self.layout_final,
            scroll: self.scroll[1],
        }
    }
}
