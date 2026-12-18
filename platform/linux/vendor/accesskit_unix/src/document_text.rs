// JadeMarkdown extension. See LICENSE-MIT and LICENSE-APACHE.
use ::atspi::Granularity;
use std::{collections::HashMap, sync::{Arc, Mutex, LazyLock, Weak}};

/// Optional authoritative text for the document object, independent of the
/// platform tree's bounded presentation children.
pub trait DocumentText: Send + Sync + 'static {
    fn character_count(&self) -> i32;
    fn caret_offset(&self) -> i32;
    fn set_caret_offset(&self, offset: i32) -> bool;
    fn text(&self, start: i32, end: i32) -> Option<String>;
    fn string_at_offset(&self, offset: i32, granularity: Granularity) -> Option<(String, i32, i32)>;
    fn scroll(&self, start: i32, end: i32) -> bool;
}

static PROVIDERS: LazyLock<Mutex<HashMap<usize, Weak<dyn DocumentText>>>> =
    LazyLock::new(Default::default);

pub(crate) fn register(id: usize, text: &Arc<dyn DocumentText>) {
    let mut registry = PROVIDERS.lock().unwrap();
    registry.retain(|_, entry| entry.strong_count() != 0);
    registry.insert(id, Arc::downgrade(text));
}

pub(crate) fn lookup(id: usize) -> Option<Weak<dyn DocumentText>> {
    PROVIDERS.lock().unwrap().get(&id).cloned()
}
