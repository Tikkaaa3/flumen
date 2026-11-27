use std::sync::Arc;

use flumen_store::ImageStore;
use gpui::Global;

/// `put` blocks on the disk, so call it on the background executor.
pub struct Images(pub Arc<ImageStore>);

impl Global for Images {}
