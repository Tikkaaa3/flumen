use std::path::PathBuf;

use flumen_model::Layout;
use flumen_store::{LoadError, OpenError, start};

use crate::block_on::block_on;

/// Starts the store at `path`, then loads the note left open, as the app's
/// first frame does. A bad row in that note no longer stops the launch: it
/// comes back here as the load's `Corrupt` error, with the same reason a
/// failed launch used to give.
pub fn start_and_load_open_note(path: PathBuf) -> Result<(), OpenError> {
    let (writer, snapshot) = start(path).wait()?;
    let Some(space) = snapshot.ui.open_space() else {
        return Ok(());
    };
    let Some(layout) = snapshot
        .spaces
        .iter()
        .find(|s| s.id() == space)
        .map(|s| s.layout())
        .filter(|layout| *layout != Layout::Pdf)
    else {
        return Ok(());
    };
    match block_on(writer.load_document(space, layout)) {
        Ok(_) => Ok(()),
        Err(LoadError::Corrupt { reason }) => {
            assert!(
                snapshot.open_document.is_none(),
                "a note that doesn't load isn't loaded at launch"
            );
            Err(OpenError::Corrupt { reason })
        }
        Err(LoadError::Stopped) => Err(OpenError::Io {
            reason: "the storage thread stopped".into(),
        }),
    }
}
