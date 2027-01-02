//! What Flumen says about the system it runs on, in a Mac's words. Windows'
//! file of the same name says the same things in its own.

use crate::i18n::tx;

/// Under Settings' Language row.
pub const SYSTEM_LANGUAGE: &str = tx("System follows the language of your Mac.");

/// After an export of notes that show PDFs from elsewhere on the disk.
pub const LINKED_PDFS_STAY: &str = tx("Linked PDFs stay where they are on your Mac.");

/// Above the Google sign-in in Settings.
pub const GOOGLE_DATA: &str = tx(
    "Flumen shows your Google events beside your tasks and adds tasks with a date to its own calendar. Your Google data goes only between this Mac and Google.",
);

/// When a restore still waits for another Flumen to end. Closing its window
/// wouldn't end it here.
pub const RESTORE_STILL_CLOSING: &str = tx("Another Flumen is still running, so your backup \
     has not been restored yet. Quit it, then start Flumen again: the \
     restore will finish then.");

/// Why an exported note counts as not written, beside its name.
pub const NOT_KEPT_AS_FILE: &str = "macOS didn't keep it as a file";

/// What restoring a backup does with the notes here now, in the folder
/// named after `folder`, the data folder.
pub fn restore_question(folder: &str) -> String {
    trf!(
        "Your current data is kept on this Mac in a folder beside Flumen’s \
         data folder, named \"{folder}-before-restore-<time>\". Nothing is \
         deleted. Flumen closes and reopens, with AI apps’ access to your \
         notes off until you turn it on again in Settings, AI apps.",
        folder = folder
    )
}

/// When the graphics can't start, for `reason`.
pub fn graphics_failure(reason: &str) -> String {
    trf!(
        "Flumen could not start its graphics (Metal).\n\n{error}\n\n\
         Restart your Mac, then start Flumen again. Your notes are safe.",
        error = reason
    )
}

/// When the library that reads PDFs isn't in the app, for `reason`.
pub fn pdfium_missing(reason: &str) -> String {
    trf!(
        "PDFs can’t open because PDFium is missing. {reason} \
         In a build from source, run scripts/fetch-pdfium.sh.",
        reason = reason
    )
}

/// When an opened file named `tag`, which shares a note with AI apps.
pub fn sharing_tag_left_off(tag: &str) -> String {
    trf!(
        "The tag {tag} was left off; tag notes yourself to share them with AI apps.",
        tag = tag
    )
}
