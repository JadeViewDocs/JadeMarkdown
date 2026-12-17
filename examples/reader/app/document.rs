//! Lifetime of an open document; the previous view survives a failed read.
use super::{perf, Reader};
use jade_markdown::ReaderDocument;
use std::{
    io::{self, Read},
    path::Path,
    sync::Arc,
};

const MAX_SOURCE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Revision {
    pub(super) document: u64,
    pub(super) layout: u64,
}

impl Reader {
    pub(super) fn document(&self) -> &Arc<ReaderDocument> {
        self.doc.as_ref().expect("document between reader events")
    }

    pub(super) fn load(&mut self, path: &Path) -> io::Result<()> {
        let path = path.canonicalize()?;
        let read = perf::start();
        let source = read_markdown(&path);
        perf::duration("read_file", read);
        let source = source?;
        if let Some(native) = &self.native {
            native.window.set_title("Jade Markdown Reader · Loading…");
        }
        self.source = Arc::new(source);
        self.file = Some(path);
        self.scroll = [0.0; 2];
        self.scroll_target = None;
        self.status.clear();
        self.trace_resources("after_read");
        self.reparse();
        Ok(())
    }

    pub(super) fn reparse(&mut self) {
        self.revision.document = self.revision.document.wrapping_add(1);
        self.invalidate();
        self.doc = None;
        self.scroll_drag = None;
        self.matches = Vec::new();
        self.active_match = 0;
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.trace_resources("old_document_released");

        let parse = perf::start();
        self.doc = Some(Arc::new(ReaderDocument::parse_with_options(
            &self.source,
            self.options,
        )));
        perf::duration("parse", parse);
        self.trace_resources("after_parse");
    }
}

fn read_markdown(path: &Path) -> io::Result<String> {
    let file = std::fs::File::open(path)?;
    let expected = file.metadata()?.len();
    if expected > MAX_SOURCE {
        return Err(io::Error::other("Markdown file is too large"));
    }
    let mut bytes = Vec::with_capacity(expected as usize);
    file.take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SOURCE {
        return Err(io::Error::other("Markdown file is too large"));
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
