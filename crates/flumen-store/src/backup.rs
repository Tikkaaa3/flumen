use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{self, Command};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flumen_model::{Day, ImageHash, SpaceId, Timestamp};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

use crate::migrate::MIGRATIONS;

const RESTORE_PENDING: &str = "restore-pending";
const MANIFEST_NAME: &str = "manifest.json";
const DB_NAME: &str = "flumen.db";
/// The database entry of a backup made before the app was renamed from
/// Focus. A restore takes it as `flumen.db`.
const LEGACY_DB_NAME: &str = "focus.db";
/// The manifest's `app` in a backup made before the rename.
const LEGACY_APP: &str = "focus";
const IMAGES_PREFIX: &str = "images/";
/// Kept PDF copies, under `pdfs/<hash>` as in the data folder.
const PDFS_PREFIX: &str = "pdfs/";
/// The small settings files of the data folder, under `settings/<name>`.
const SETTINGS_PREFIX: &str = "settings/";
/// The images a backup left out because their files were already gone when
/// it was made, one hash a line. Only a backup that left one out has it.
const MISSING_IMAGES_NAME: &str = "missing-images.txt";
/// The kept PDF copies a backup left out the same way, one hash a line.
const MISSING_PDFS_NAME: &str = "missing-pdfs.txt";
/// The pinned versions of Recent AI changes (`crate::PINNED_DIR`), a file
/// each, and the list that names them. They go with the notes: a restore
/// brings back what AI apps changed and the versions to go back to.
const PINS_PREFIX: &str = "pinned-versions/";
const AI_CHANGES_NAME: &str = "ai-changes.json";
/// The settings files a backup keeps and a restore brings back: how the app
/// looks, the pens, the companion bar, the open tabs and notes bar, and the
/// keys AI apps gave diagram items. Each belongs to the notes or to the
/// person's own setup, so it should travel with them.
const BACKED_UP_SETTINGS: [&str; 5] = [
    "appearance.json",
    "drawing.json",
    "companion.json",
    "tabs.json",
    "diagram-keys.json",
];
/// The settings files a restore keeps from the folder it replaces and never
/// takes from a backup. `mcp.json` says which AI apps may reach the notes:
/// a restore must not widen that access, or switch it on for apps that this
/// computer never connected. `ai-models.json` only remembers which model
/// each app last named on this computer.
const KEPT_SETTINGS: [&str; 2] = ["mcp.json", "ai-models.json"];
/// The largest settings file a backup takes. Each is a few kilobytes; one
/// bigger than this is left out rather than letting a restore write it.
const MAX_SETTINGS_ENTRY: u64 = 16 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BackupSummary {
    pub spaces: usize,
    pub images: usize,
    pub bytes: u64,
    /// Images the notes name whose files weren't in the data folder: the
    /// backup leaves them out instead of failing, and names and counts them
    /// in the archive.
    pub missing_images: usize,
    /// Kept PDF copies left out the same way.
    pub missing_pdfs: usize,
    /// Pinned versions the list of Recent AI changes names whose files were
    /// already gone, while the list stayed the same: its Undo can't read
    /// them in the live folder either.
    pub missing_pins: usize,
}

impl BackupSummary {
    /// Every file the backup left out: images, PDF copies, and pins.
    pub fn left_out(&self) -> usize {
        self.missing_images + self.missing_pdfs + self.missing_pins
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BackupError {
    /// A backup or a restore already holds the store's job slot.
    Busy,
    Failed {
        reason: String,
    },
    Io {
        reason: String,
    },
    Stopped,
    /// `missing` files the notes name are gone, so the backup would be
    /// incomplete, and something is already at the chosen path, or its
    /// state can't be read: an incomplete backup only ever takes a new
    /// name, so whatever is there is kept byte for byte.
    WouldReplace {
        missing: usize,
    },
    /// The list of Recent AI changes changed while the notes were copied,
    /// or before a pin it names was read, as an AI app's edit does. The
    /// backup would hold notes, a list, or pins from different moments, so
    /// it stops and the old one stays; a second try usually works.
    AiChangesMoved,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RestoreInfo {
    pub schema: u32,
    pub created_at: Timestamp,
    pub spaces: usize,
    pub images: usize,
    /// Images the backup's notes name that it left out because their files
    /// were already missing when it was made.
    pub missing_images: usize,
    /// Kept PDF copies it left out the same way. `None` for a backup made
    /// before they were counted, which may have left some out unnamed.
    pub missing_pdfs: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RestoreError {
    /// A backup or a restore already holds the store's job slot.
    Busy,
    Io {
        reason: String,
    },
    InvalidArchive {
        reason: String,
    },
    InvalidManifest {
        reason: String,
    },
    TooNew {
        found: u32,
        supported: u32,
    },
    BadImageHash {
        entry: String,
    },
    CorruptDatabase {
        reason: String,
    },
}

pub(crate) struct DbCopy {
    pub(crate) schema: u32,
    pub(crate) spaces: usize,
    pub(crate) images: Vec<String>,
    /// The hashes of the PDF copies notes keep.
    pub(crate) pdfs: Vec<String>,
}

/// The one backup or restore preparation running in this process. Two can
/// share the data folder and a chosen zip, so they must not overlap.
static JOB: Mutex<Option<&'static str>> = Mutex::new(None);

#[cfg(test)]
pub(crate) mod inject {
    //! Faults a test arms for one path: a backup's zip or the database it
    //! copies, or a restore's data folder. Only an operation on that path
    //! takes it, once, so tests on other paths running at the same time
    //! never fire or use it up, and dropping the guard disarms whatever is
    //! left.

    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum Fault {
        /// The database copy fails once its file is made, armed for the
        /// live database's path.
        Copy,
        /// The rename that puts the new zip in place fails.
        Replace,
        /// Reading an image into the zip fails partway.
        ImageRead,
        /// Something makes a file at the zip's path just before the new zip
        /// is put there, after the backup checked it was free.
        Taken,
        /// A restore's swap stops at this step, as a kill there would.
        Swap(u8),
        /// An AI app's edit lands after the backup read the list of Recent
        /// AI changes and before it copied the notes. Armed with an action.
        AiEditBeforeCopy,
        /// An AI app's edit lands after the copy and before the backup
        /// reads the pins. Armed with an action.
        AiEditBeforePins,
        /// An AI app's edit lands after the backup read the pins and before
        /// it writes the zip. Armed with an action.
        AiEditBeforeZip,
    }

    type Action = Box<dyn FnOnce() + Send>;
    type Entry = (PathBuf, Fault, Option<Action>);

    static ARMED: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

    fn armed() -> std::sync::MutexGuard<'static, Vec<Entry>> {
        ARMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[must_use]
    pub(crate) struct Armed {
        path: PathBuf,
        fault: Fault,
    }

    impl Armed {
        /// Whether the fault is still waiting to fire.
        pub(crate) fn pending(&self) -> bool {
            armed()
                .iter()
                .any(|(path, fault, _)| *path == self.path && *fault == self.fault)
        }
    }

    impl Drop for Armed {
        fn drop(&mut self) {
            let mut armed = armed();
            if let Some(ix) = armed
                .iter()
                .position(|(path, fault, _)| *path == self.path && *fault == self.fault)
            {
                armed.remove(ix);
            }
        }
    }

    /// Arms `fault` for operations on `path` only.
    pub(crate) fn arm(path: &Path, fault: Fault) -> Armed {
        armed().push((path.to_path_buf(), fault, None));
        Armed {
            path: path.to_path_buf(),
            fault,
        }
    }

    /// Arms `fault` for `path` with what happens when it fires, such as
    /// another writer's edit landing at that moment.
    pub(crate) fn arm_with(
        path: &Path,
        fault: Fault,
        action: impl FnOnce() + Send + 'static,
    ) -> Armed {
        armed().push((path.to_path_buf(), fault, Some(Box::new(action))));
        Armed {
            path: path.to_path_buf(),
            fault,
        }
    }

    /// Whether `fault` is armed for `path`; it fires once, running its
    /// action if it has one.
    pub(crate) fn take(path: &Path, fault: Fault) -> bool {
        let action = {
            let mut armed = armed();
            match armed.iter().position(|(p, f, _)| p == path && *f == fault) {
                Some(ix) => armed.remove(ix).2,
                None => return false,
            }
        };
        if let Some(action) = action {
            action();
        }
        true
    }
}

/// A swap step a test stops at, as a kill there would.
fn swap_stop(_data_dir: &Path, _step: u8) -> io::Result<()> {
    #[cfg(test)]
    if inject::take(_data_dir, inject::Fault::Swap(_step)) {
        return Err(io::Error::other("the restore stopped in a test"));
    }
    Ok(())
}

/// Holds `JOB` until dropped.
pub(crate) struct JobGuard;

impl JobGuard {
    pub(crate) fn acquire(kind: &'static str) -> Option<JobGuard> {
        let mut job = JOB.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if job.is_some() {
            return None;
        }
        *job = Some(kind);
        Some(JobGuard)
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        *JOB.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

/// Default file name for the save dialog: `Flumen backup <YYYY-MM-DD>.zip`.
pub fn default_backup_name(day: Day) -> String {
    let (year, month, day) = day.civil();
    format!("Flumen backup {year:04}-{month:02}-{day:02}.zip")
}

/// Copies the live database using SQLite's online backup API (never `VACUUM`,
/// so FTS5 rowids stay intact) and reads the manifest counts from the same
/// connection. Runs on the writer thread after pending batches commit.
pub(crate) fn copy_database(conn: &Connection, dest: &Path) -> Result<DbCopy, BackupError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(io_backup_error)?;
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    let mut dst = Connection::open(dest).map_err(sql_backup_error)?;
    #[cfg(test)]
    if inject::take(
        Path::new(conn.path().unwrap_or_default()),
        inject::Fault::Copy,
    ) {
        return Err(BackupError::Failed {
            reason: "the database copy failed in a test".into(),
        });
    }
    {
        let backup = rusqlite::backup::Backup::new(conn, &mut dst).map_err(sql_backup_error)?;
        backup.step(-1).map_err(sql_backup_error)?;
    }
    // Switching the copy's header from WAL (2) to rollback (1) changes only
    // bytes 18..19 of page 1, never rowids, so a read-only check can open the
    // extracted file without creating -wal/-shm beside it. The pragma must
    // succeed, or the extracted copy would be a WAL database with no WAL file.
    dst.pragma_update(None, "journal_mode", "DELETE")
        .map_err(sql_backup_error)?;
    drop(dst);

    let schema: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql_backup_error)?;
    let spaces: i64 = conn
        .query_row(
            "SELECT count(*) FROM space WHERE id != ?1",
            [SpaceId::INBOX.to_bytes()],
            |row| row.get(0),
        )
        .map_err(sql_backup_error)?;
    let images = used_images_vec(conn).map_err(sql_backup_error)?;
    let pdfs = kept_pdfs_vec(conn).map_err(sql_backup_error)?;
    Ok(DbCopy {
        schema,
        spaces: spaces.max(0) as usize,
        images,
        pdfs,
    })
}

/// The hashes of the PDF copies notes keep, in the Trash too. Empty before
/// the file has a `pdf` table.
pub(crate) fn kept_pdfs_vec(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let has_table: bool = conn.query_row(
        "SELECT count(*) = 1 FROM sqlite_schema WHERE type = 'table' AND name = 'pdf'",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare("SELECT DISTINCT hash FROM pdf WHERE kept = 1 ORDER BY hash")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.collect()
}

pub(crate) fn used_images_set(conn: &Connection) -> rusqlite::Result<BTreeSet<String>> {
    Ok(used_images_vec(conn)?.into_iter().collect())
}

fn used_images_vec(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < 11 {
        return Ok(Vec::new());
    }
    let mut used = BTreeSet::new();
    let mut stmt =
        conn.prepare("SELECT DISTINCT image FROM block WHERE image IS NOT NULL ORDER BY image")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    for row in rows {
        used.insert(row?);
    }
    // Also preserve images referenced inline in flashcard text (`![caption](image:<hash>)`),
    // anywhere in a line, as a paste or a drop into a card puts them.
    let mut card_stmt =
        conn.prepare("SELECT text FROM block WHERE kind = 'card' AND text LIKE '%](%'")?;
    let card_rows = card_stmt.query_map([], |row| row.get::<_, String>(0))?;
    for row in card_rows {
        card_text_images(&row?, &mut used);
    }
    // A note page's cover (migration 44).
    if version >= 44 {
        let mut stmt = conn.prepare("SELECT DISTINCT cover FROM space WHERE cover IS NOT NULL")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            used.insert(row?);
        }
    }
    // Versions in note history keep the images they show (migration 38).
    if version >= 38 {
        let mut stmt = conn.prepare("SELECT DISTINCT image FROM note_version_image")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            used.insert(row?);
        }
    }
    Ok(used.into_iter().collect())
}

/// Adds the images a card's text shows inline (`![caption](image:<hash>)`),
/// anywhere in a line, as a paste or a drop into a card puts them.
pub(crate) fn card_text_images(text: &str, used: &mut BTreeSet<String>) {
    for (_, hash) in flumen_model::image_tokens(text) {
        used.insert(hash.to_hex());
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("![")
            && let Some((_, after)) = rest.split_once("](")
            && let Some(target) = after.strip_suffix(')')
        {
            let hex = target
                .trim()
                .strip_prefix("image:")
                .unwrap_or(target.trim());
            if let Some(hash) = flumen_model::ImageHash::parse(hex) {
                used.insert(hash.to_hex());
            }
        }
    }
}

pub(crate) struct TempFileGuard(pub(crate) PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn temp_db_path() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "flumen-backup-{}-{}.db",
        process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Builds a `.part` file beside `zip_path` from the copied database and the
/// used image files in `<data_dir>/images`, syncs it, and renames it to
/// `zip_path`. Runs off the writer thread so typing isn't blocked while
/// compressing. The part name is unique to the job, so no other backup can
/// remove or rename it.
pub(crate) fn write_backup_zip(
    temp_db: PathBuf,
    copy: DbCopy,
    data_dir: &Path,
    zip_path: &Path,
    created_at: Timestamp,
    ai_list: Option<Vec<u8>>,
) -> Result<BackupSummary, BackupError> {
    let _temp_guard = TempFileGuard(temp_db.clone());
    if let Some(parent) = zip_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(io_backup_error)?;
    }
    // Only an image whose file is truly absent (deleted by hand, or named by
    // text pasted from another data folder) is left out, named in the
    // archive and counted. One that is there but can't be read (no access,
    // a drive error, a folder in its place) fails the backup, so the last
    // one stays.
    // The pinned versions the list read before the copy names, read whole
    // now, with the images they show, as history keeps its own. Held in
    // memory, an AI edit from here on can't take one out of the backup.
    #[cfg(test)]
    let _ = inject::take(zip_path, inject::Fault::AiEditBeforePins);
    let pins = backup_pins(data_dir, ai_list.as_deref())?;
    #[cfg(test)]
    let _ = inject::take(zip_path, inject::Fault::AiEditBeforeZip);
    let mut wanted: BTreeSet<String> = copy.images.iter().cloned().collect();
    for (_, bytes) in &pins.held {
        wanted.extend(
            crate::versions::pin_images(bytes).ok_or_else(|| BackupError::Io {
                reason: "a pinned version of Recent AI changes is damaged".into(),
            })?,
        );
    }
    let images_dir = data_dir.join("images");
    let mut images: Vec<&String> = Vec::new();
    let mut missing: Vec<&String> = Vec::new();
    for hash in &wanted {
        let img_path = images_dir.join(hash);
        match fs::metadata(&img_path) {
            Ok(meta) if meta.is_file() => images.push(hash),
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(hash),
            Ok(_) => {
                return Err(BackupError::Io {
                    reason: format!("{}: not a file", img_path.display()),
                });
            }
            Err(e) => {
                return Err(BackupError::Io {
                    reason: format!("{}: {e}", img_path.display()),
                });
            }
        }
    }
    let pdfs_dir = data_dir.join("pdfs");
    let mut pdfs_left_out: Vec<&String> = Vec::new();
    for hash in &copy.pdfs {
        let pdf_path = pdfs_dir.join(hash);
        match fs::metadata(&pdf_path) {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => pdfs_left_out.push(hash),
            Ok(_) => {
                return Err(BackupError::Io {
                    reason: format!("{}: not a file", pdf_path.display()),
                });
            }
            Err(e) => {
                return Err(BackupError::Io {
                    reason: format!("{}: {e}", pdf_path.display()),
                });
            }
        }
    }
    let left_out = missing.len() + pdfs_left_out.len() + pins.missing;
    // A backup that leaves files out never takes the place of anything: not
    // a complete backup, not an older incomplete one, not a file this can't
    // read or tell apart. It goes only to a name that is free, and a path
    // whose state can't be read counts as taken. The final step checks
    // again, without replacing, so a file made meanwhile is kept too.
    if left_out > 0 {
        destination_free(zip_path, left_out)?;
    }
    let part = unique_part_path(zip_path);
    let _ = fs::remove_file(&part);
    let result = (|| -> Result<u64, BackupError> {
        let file = File::create(&part).map_err(io_backup_error)?;
        let mut zip = ZipWriter::new(file);

        let manifest = format!(
            "{{ \"app\": \"flumen\", \"format\": 1, \"schema\": {}, \"created_at\": {}, \"spaces\": {}, \"images\": {}, \"missing_images\": {}, \"missing_pdfs\": {}, \"missing_pins\": {} }}\n",
            copy.schema,
            created_at.as_millis(),
            copy.spaces,
            images.len(),
            missing.len(),
            pdfs_left_out.len(),
            pins.missing
        );
        zip.write_entry(MANIFEST_NAME, manifest.as_bytes(), ZipMethod::Stored)
            .map_err(io_backup_error)?;
        for (name, hashes) in [
            (MISSING_IMAGES_NAME, &missing),
            (MISSING_PDFS_NAME, &pdfs_left_out),
        ] {
            if !hashes.is_empty() {
                let list: String = hashes.iter().map(|hash| format!("{hash}\n")).collect();
                zip.write_entry(name, list.as_bytes(), ZipMethod::Stored)
                    .map_err(io_backup_error)?;
            }
        }

        let mut db_file = File::open(&temp_db).map_err(io_backup_error)?;
        let db_len = db_file.metadata().map_err(io_backup_error)?.len();
        zip.write_entry_from_reader(DB_NAME, &mut db_file, ZipMethod::Deflated, Some(db_len))
            .map_err(io_backup_error)?;
        drop(db_file);

        for hash in &images {
            let img_path = images_dir.join(hash);
            #[cfg(test)]
            if inject::take(zip_path, inject::Fault::ImageRead) {
                return Err(BackupError::Io {
                    reason: format!("{}: a read failed in a test", img_path.display()),
                });
            }
            let mut img_file = File::open(&img_path).map_err(|e| BackupError::Io {
                reason: format!("{}: {e}", img_path.display()),
            })?;
            let img_len = img_file
                .metadata()
                .map_err(|e| BackupError::Io {
                    reason: format!("{}: {e}", img_path.display()),
                })?
                .len();
            let entry_name = format!("{IMAGES_PREFIX}{hash}");
            zip.write_entry_from_reader(
                &entry_name,
                &mut img_file,
                ZipMethod::Stored,
                Some(img_len),
            )
            .map_err(io_backup_error)?;
        }

        // A kept copy deleted from the folder by hand is left out rather than
        // failing every backup: its note shows the file as missing either way.
        // One that is there but can't be read fails the backup.
        let pdfs_dir = data_dir.join("pdfs");
        for hash in &copy.pdfs {
            let pdf_path = pdfs_dir.join(hash);
            if pdfs_left_out.contains(&hash) {
                continue;
            }
            let mut pdf_file = File::open(&pdf_path).map_err(|e| BackupError::Io {
                reason: format!("{}: {e}", pdf_path.display()),
            })?;
            let pdf_len = pdf_file
                .metadata()
                .map_err(|e| BackupError::Io {
                    reason: format!("{}: {e}", pdf_path.display()),
                })?
                .len();
            zip.write_entry_from_reader(
                &format!("{PDFS_PREFIX}{hash}"),
                &mut pdf_file,
                ZipMethod::Stored,
                Some(pdf_len),
            )
            .map_err(io_backup_error)?;
        }

        // The pins as read above, and the list as read before the copy:
        // never a later list than the notes it describes.
        for (name, bytes) in &pins.held {
            zip.write_entry(&format!("{PINS_PREFIX}{name}"), bytes, ZipMethod::Deflated)
                .map_err(io_backup_error)?;
        }
        if let Some(bytes) = &ai_list {
            zip.write_entry(AI_CHANGES_NAME, bytes, ZipMethod::Deflated)
                .map_err(io_backup_error)?;
        }

        // A settings file the person never changed doesn't exist yet, and
        // one that can't be read leaves the app's defaults on a restore.
        // Each is read whole first: the app may rewrite one meanwhile, and
        // a length read before the bytes could then disagree with them.
        for name in BACKED_UP_SETTINGS {
            let path = data_dir.join(name);
            let Ok(len) = fs::metadata(&path).map(|meta| meta.len()) else {
                continue;
            };
            if len > MAX_SETTINGS_ENTRY {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            if bytes.len() as u64 > MAX_SETTINGS_ENTRY {
                continue;
            }
            zip.write_entry_from_reader(
                &format!("{SETTINGS_PREFIX}{name}"),
                &mut bytes.as_slice(),
                ZipMethod::Deflated,
                Some(bytes.len() as u64),
            )
            .map_err(io_backup_error)?;
        }

        let file = zip.finish().map_err(io_backup_error)?;
        crate::export::sync_file(&file).map_err(io_backup_error)?;
        let len = file.metadata().map_err(io_backup_error)?.len();
        drop(file);
        #[cfg(test)]
        if inject::take(zip_path, inject::Fault::Replace) {
            return Err(BackupError::Io {
                reason: "the replacing rename failed in a test".into(),
            });
        }
        #[cfg(test)]
        if inject::take(zip_path, inject::Fault::Taken) {
            fs::write(zip_path, b"made while the backup ran").map_err(io_backup_error)?;
        }
        if left_out > 0 {
            // Only to a free name, in one step that fails if anything got
            // there since the check.
            match rename_no_replace(&part, zip_path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(BackupError::WouldReplace { missing: left_out });
                }
                Err(e) => return Err(io_backup_error(e)),
            }
        } else {
            // `rename` replaces a backup already at the chosen name in one
            // step (MoveFileExW with MOVEFILE_REPLACE_EXISTING), so the old
            // one stays whole until the new one, synced, takes its place.
            // Nothing removes it first.
            rename_with_retry(&part, zip_path).map_err(io_backup_error)?;
        }
        crate::export::sync_parent(zip_path);
        Ok(len)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    let bytes = result?;
    Ok(BackupSummary {
        spaces: copy.spaces,
        images: images.len(),
        bytes,
        missing_images: missing.len(),
        missing_pdfs: pdfs_left_out.len(),
        missing_pins: pins.missing,
    })
}

/// The list of Recent AI changes as it is on disk now, `None` when there
/// is none yet. One that can't be read fails the backup rather than leave
/// it out unsaid.
pub(crate) fn read_ai_list(data_dir: &Path) -> Result<Option<Vec<u8>>, BackupError> {
    match fs::read(data_dir.join(AI_CHANGES_NAME)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_backup_error(e)),
    }
}

/// The pinned versions a backup holds, read whole.
struct BackupPins {
    held: Vec<(String, Vec<u8>)>,
    /// Pins the list names whose files were already gone.
    missing: usize,
}

/// The pins `list` names, the list of Recent AI changes read before the
/// notes were copied. A pin it names that is gone while the list on disk
/// is still `list` was gone before the backup began, and is counted as
/// left out; gone after a change to the list, the backup stops. A list
/// that isn't one, which the app keeps aside with every pin, takes every
/// pin; no list takes none. A name that isn't a pin's is no pin.
fn backup_pins(data_dir: &Path, list: Option<&[u8]>) -> Result<BackupPins, BackupError> {
    let dir = data_dir.join(crate::PINNED_DIR);
    let names: Vec<String> = match list.map(pin_names) {
        None => Vec::new(),
        Some(Some(names)) => names,
        Some(None) => pinned_versions(data_dir)
            .map_err(io_backup_error)?
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
    };
    let mut pins = BackupPins {
        held: Vec::new(),
        missing: 0,
    };
    for name in names {
        let path = dir.join(&name);
        match fs::read(&path) {
            Ok(bytes) => pins.held.push((name, bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if read_ai_list(data_dir)?.as_deref() != list {
                    return Err(BackupError::AiChangesMoved);
                }
                pins.missing += 1;
            }
            Err(e) => {
                return Err(BackupError::Io {
                    reason: format!("{}: {e}", path.display()),
                });
            }
        }
    }
    Ok(pins)
}

/// The pin file names a list of Recent AI changes holds, each once, or
/// `None` when it isn't such a list.
fn pin_names(list: &[u8]) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_slice(list).ok()?;
    let changes = value.get("changes")?.as_array()?;
    let names: BTreeSet<String> = changes
        .iter()
        .filter_map(|change| change.get("pin")?.as_str())
        .filter(|name| crate::is_pin_file_name(name))
        .map(str::to_owned)
        .collect();
    Some(names.into_iter().collect())
}

/// The pinned version files in the data folder, by name. Other files there
/// are not pins and stay out.
fn pinned_versions(data_dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(data_dir.join(crate::PINNED_DIR)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut pins = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if is_pin_name(&name) && entry.file_type()?.is_file() {
            pins.push((name, entry.path()));
        }
    }
    pins.sort();
    Ok(pins)
}

fn is_pin_name(name: &str) -> bool {
    is_safe_single_name(name) && crate::is_pin_file_name(name)
}

/// Fails unless nothing is at `zip`: an incomplete backup takes only a free
/// name. A path whose state can't be read counts as taken.
fn destination_free(zip: &Path, missing: usize) -> Result<(), BackupError> {
    match fs::symlink_metadata(zip) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(BackupError::WouldReplace { missing }),
        Err(e) => Err(BackupError::Io {
            reason: format!("{}: {e}", zip.display()),
        }),
    }
}

/// Renames `from` to `to` only if nothing is at `to`, in one step: an
/// `AlreadyExists` error otherwise, and `to` is untouched.
#[cfg(windows)]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let wide = |path: &Path| -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (from, to) = (wide(from), wide(to));
    let mut attempts = 0;
    loop {
        // SAFETY: both are NUL-terminated wide strings that outlive the
        // call. Without MOVEFILE_REPLACE_EXISTING it never replaces `to`.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // ERROR_FILE_EXISTS and ERROR_ALREADY_EXISTS.
        if matches!(err.raw_os_error(), Some(80 | 183)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, err));
        }
        if err.kind() == io::ErrorKind::PermissionDenied && attempts < 100 {
            attempts += 1;
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        return Err(err);
    }
}

/// As above. macOS has a rename for it, which most USB sticks can't do:
/// exFAT and FAT only say so. There [`rename_to_claimed`] does it.
#[cfg(target_os = "macos")]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    const RENAME_EXCL: c_uint = 0x4;
    // ENOTSUP and EOPNOTSUPP. Rust has a name only for the second.
    const NOT_SUPPORTED: [i32; 2] = [45, 102];
    let old = CString::new(from.as_os_str().as_bytes())?;
    let new = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are NUL-terminated and outlive the call.
    if unsafe { renamex_np(old.as_ptr(), new.as_ptr(), RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(code) if NOT_SUPPORTED.contains(&code) => rename_to_claimed(from, to),
        _ => Err(error),
    }
}

/// Takes the name `to` with an empty file, which fails if anything has it,
/// and then has `from` replace that file.
#[cfg(target_os = "macos")]
fn rename_to_claimed(from: &Path, to: &Path) -> io::Result<()> {
    File::create_new(to)?;
    let renamed = fs::rename(from, to);
    // Only the empty file made here goes, not one that came in its place.
    if renamed.is_err() && fs::symlink_metadata(to).is_ok_and(|meta| meta.len() == 0) {
        let _ = fs::remove_file(to);
    }
    renamed
}

/// As above, by a hard link that fails if `to` exists, then dropping `from`.
#[cfg(not(any(windows, target_os = "macos")))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    fs::remove_file(from)
}

/// Validates the archive's entry names and manifest without extracting, so the
/// confirm dialog can show the backup's date and Space count before touching disk.
pub fn read_backup_info(zip: &Path) -> Result<RestoreInfo, RestoreError> {
    let file = File::open(zip).map_err(io_restore_error)?;
    let mut archive = ZipReader::open(file)?;
    validate_entry_names(&archive)?;
    read_and_validate_manifest(&mut archive)
}

/// Validates every rule in the backup contract before touching `data_dir`,
/// extracts `flumen.db` and `images/*` into a new sibling staging folder
/// `<data>.restore-<stamp>`, and writes `<data>/restore-pending`. Refuses to
/// run while a backup or another restore is preparing.
pub fn prepare_restore(zip: &Path, data_dir: &Path) -> Result<RestoreInfo, RestoreError> {
    let _job = JobGuard::acquire("restore").ok_or(RestoreError::Busy)?;
    let file = File::open(zip).map_err(io_restore_error)?;
    let mut archive = ZipReader::open(file)?;
    validate_entry_names(&archive)?;
    let info = read_and_validate_manifest(&mut archive)?;
    let left_out = read_missing_list(&mut archive, MISSING_IMAGES_NAME, info.missing_images)?;
    let left_out_pdfs = read_missing_list(
        &mut archive,
        MISSING_PDFS_NAME,
        info.missing_pdfs.unwrap_or(0),
    )?;

    let (parent, dir_name) = split_data_dir(data_dir)?;
    fs::create_dir_all(&parent).map_err(io_restore_error)?;
    let stamp = unique_stamp(&parent, &dir_name);
    let staging_name = format!("{dir_name}.restore-{stamp}");
    let staging_dir = parent.join(&staging_name);
    // Fail rather than delete a folder this job did not create.
    fs::create_dir(&staging_dir).map_err(io_restore_error)?;

    let extracted = (|| -> Result<(), RestoreError> {
        let mut extracted_images = BTreeSet::new();
        let mut extracted_pdfs = BTreeSet::new();
        let names: Vec<String> = archive.entries.keys().cloned().collect();
        for name in &names {
            if name == MANIFEST_NAME
                || name == MISSING_IMAGES_NAME
                || name == MISSING_PDFS_NAME
                || name == IMAGES_PREFIX
                || name == PDFS_PREFIX
                || name == PINS_PREFIX
                || name == SETTINGS_PREFIX
            {
                continue;
            }
            if let Some(pin) = name.strip_prefix(PINS_PREFIX) {
                let dir = staging_dir.join(crate::PINNED_DIR);
                fs::create_dir_all(&dir).map_err(io_restore_error)?;
                let mut file = File::create(dir.join(pin)).map_err(io_restore_error)?;
                archive
                    .read_entry_to(name, &mut file)
                    .map_err(stream_restore_error)?;
                file.sync_all().map_err(io_restore_error)?;
                continue;
            }
            if name == AI_CHANGES_NAME {
                let declared = archive
                    .entries
                    .get(name)
                    .map_or(0, |entry| entry.uncompressed_size);
                if declared > MAX_SETTINGS_ENTRY {
                    return Err(RestoreError::InvalidArchive {
                        reason: format!("entry {name} declares {declared} bytes"),
                    });
                }
                let mut file =
                    File::create(staging_dir.join(AI_CHANGES_NAME)).map_err(io_restore_error)?;
                archive
                    .read_entry_to(name, &mut file)
                    .map_err(stream_restore_error)?;
                file.sync_all().map_err(io_restore_error)?;
                continue;
            }
            if let Some(settings) = name.strip_prefix(SETTINGS_PREFIX) {
                // A settings file a later version keeps is skipped, and one
                // this list leaves out, such as `mcp.json`, never comes back.
                if BACKED_UP_SETTINGS.contains(&settings) {
                    let declared = archive
                        .entries
                        .get(name)
                        .map_or(0, |entry| entry.uncompressed_size);
                    if declared > MAX_SETTINGS_ENTRY {
                        return Err(RestoreError::InvalidArchive {
                            reason: format!("entry {name} declares {declared} bytes"),
                        });
                    }
                    let mut file =
                        File::create(staging_dir.join(settings)).map_err(io_restore_error)?;
                    archive
                        .read_entry_to(name, &mut file)
                        .map_err(stream_restore_error)?;
                    file.sync_all().map_err(io_restore_error)?;
                }
                continue;
            }
            if name == DB_NAME || name == LEGACY_DB_NAME {
                // A multi-gigabyte database streams straight to its staging
                // file: the entry never sits in memory here.
                let db_path = staging_dir.join(DB_NAME);
                let mut file = File::create(&db_path).map_err(io_restore_error)?;
                archive
                    .read_entry_to(name, &mut file)
                    .map_err(stream_restore_error)?;
                file.sync_all().map_err(io_restore_error)?;
                continue;
            }
            if let Some(hash_str) = name.strip_prefix(IMAGES_PREFIX) {
                let expected =
                    ImageHash::parse(hash_str).ok_or_else(|| RestoreError::BadImageHash {
                        entry: name.clone(),
                    })?;
                let images_dir = staging_dir.join("images");
                fs::create_dir_all(&images_dir).map_err(io_restore_error)?;
                let image_path = images_dir.join(hash_str);
                let file = File::create(&image_path).map_err(io_restore_error)?;
                let mut writer = HashingWriter::new(file);
                archive
                    .read_entry_to(name, &mut writer)
                    .map_err(stream_restore_error)?;
                let (file, digest) = writer.finish();
                file.sync_all().map_err(io_restore_error)?;
                let actual = ImageHash::from_bytes(digest);
                if actual != expected {
                    return Err(RestoreError::BadImageHash {
                        entry: name.clone(),
                    });
                }
                extracted_images.insert(hash_str.to_owned());
            }
            if let Some(hash_str) = name.strip_prefix(PDFS_PREFIX) {
                let expected =
                    ImageHash::parse(hash_str).ok_or_else(|| RestoreError::BadImageHash {
                        entry: name.clone(),
                    })?;
                let pdfs_dir = staging_dir.join("pdfs");
                fs::create_dir_all(&pdfs_dir).map_err(io_restore_error)?;
                let file = File::create(pdfs_dir.join(hash_str)).map_err(io_restore_error)?;
                let mut writer = HashingWriter::new(file);
                archive
                    .read_entry_to(name, &mut writer)
                    .map_err(stream_restore_error)?;
                let (file, digest) = writer.finish();
                file.sync_all().map_err(io_restore_error)?;
                if ImageHash::from_bytes(digest) != expected {
                    return Err(RestoreError::BadImageHash {
                        entry: name.clone(),
                    });
                }
                extracted_pdfs.insert(hash_str.to_owned());
            }
        }

        validate_staged_database(
            &staging_dir.join(DB_NAME),
            info.schema,
            &extracted_images,
            &left_out,
        )?;
        // A backup that counts the PDF copies it left out must hold every
        // other one its notes keep. One made before they were counted may
        // have left some out unnamed, so its notes show those as missing.
        if info.missing_pdfs.is_some() {
            check_staged_pdfs(&staging_dir.join(DB_NAME), &extracted_pdfs, &left_out_pdfs)?;
        }
        check_staged_database_opens(&staging_dir)?;
        Ok(())
    })();

    if let Err(err) = extracted {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    // Touch `data_dir` only after the staging folder is complete and verified.
    fs::create_dir_all(data_dir).map_err(|e| {
        let _ = fs::remove_dir_all(&staging_dir);
        io_restore_error(e)
    })?;
    let marker = data_dir.join(RESTORE_PENDING);
    let marker_part = part_path(&marker);
    let _ = fs::remove_file(&marker_part);
    if let Err(err) = write_file_synced(&marker_part, format!("{staging_name}\n").as_bytes())
        .and_then(|()| fs::rename(&marker_part, &marker))
    {
        let _ = fs::remove_file(&marker_part);
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(io_restore_error(err));
    }

    Ok(info)
}

/// True when `data_dir` has a pending or half-finished restore to complete at
/// startup.
pub fn has_pending_restore(data_dir: &Path) -> bool {
    if data_dir.join(RESTORE_PENDING).is_file() {
        return true;
    }
    let Ok((parent, dir_name)) = split_data_dir_io(data_dir) else {
        return false;
    };
    // A marker in a `<name>-before-restore-*` folder only means a restore is
    // waiting while `data_dir` itself is gone: that is the gap between the
    // two swap renames. Once a complete `data_dir` is back in place, the swap
    // finished and the marker is cleanup step 3 could not do. Its folder holds
    // the old data, and `finish_pending_restore` would never restore from it,
    // so counting it would make every later launch think a restore waits.
    if is_staging_complete(data_dir) {
        return false;
    }
    !before_restore_markers(&parent, &dir_name).is_empty()
}

/// Cancels a restore that `prepare_restore` readied but that will not be
/// restarted: removes `<data>/restore-pending` and the staging folder it
/// names. A folder this marker does not name is left alone.
pub fn cancel_restore(data_dir: &Path) -> io::Result<()> {
    let marker = data_dir.join(RESTORE_PENDING);
    let staging = fs::read_to_string(&marker).ok().and_then(|text| {
        let name = text.lines().next().unwrap_or("").trim().to_owned();
        let (_, dir_name) = split_data_dir_io(data_dir).ok()?;
        let expected = format!("{dir_name}.restore-");
        (name.starts_with(&expected) && is_safe_single_name(&name)).then_some(name)
    });
    // The marker goes first: a kill before the folder is removed leaves the
    // next launch nothing to restore.
    match fs::remove_file(&marker) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if let Some(name) = staging {
        let (parent, _) = split_data_dir_io(data_dir)?;
        match fs::remove_dir_all(parent.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Completes or rolls back a pending restore before the database opens.
///
/// Swap steps:
/// 1. Rename `<data_dir>` -> `<name>-before-restore-<stamp>` (which carries
///    `restore-pending` inside it during the step).
/// 2. Rename `<name>.restore-<stamp>` -> `<data_dir>`.
/// 3. Delete `<name>-before-restore-<stamp>/restore-pending`.
///
/// Every step is a rename, so a kill at any point leaves either:
/// - Before step 1: `data_dir/restore-pending` + staging folder -> finished on
///   next start (or rolled back by removing `restore-pending` if staging is
///   incomplete).
/// - Between step 1 and step 2: `data_dir` absent, `<name>-before-restore-<stamp>`
///   holding `restore-pending` -> finished on next start by renaming staging to
///   `data_dir`, or rolled back by renaming `<name>-before-restore-<stamp>` back
///   to `data_dir` if staging is missing/incomplete.
/// - Between step 2 and step 3: `data_dir` already restored -> step 3 removes the
///   leftover marker in `<name>-before-restore-<stamp>`.
///
/// Returns `Ok(Some(before_restore_dir))` when a restore completed into
/// `data_dir`, or `Ok(None)` when no restore was pending or an incomplete one
/// was rolled back.
pub fn finish_pending_restore(data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let Ok((parent, dir_name)) = split_data_dir_io(data_dir) else {
        return Ok(None);
    };

    // Case 1: `data_dir` exists and holds `restore-pending` (before step 1).
    let marker = data_dir.join(RESTORE_PENDING);
    if marker.is_file() {
        let staging_name = fs::read_to_string(&marker).unwrap_or_default();
        let staging_name = staging_name.lines().next().unwrap_or("").trim();
        let prefix = format!("{dir_name}.restore-");
        let Some(stamp) = staging_name
            .strip_prefix(&prefix)
            .filter(|s| !s.is_empty() && is_safe_single_name(staging_name))
        else {
            remove_pending_marker(data_dir);
            return Ok(None);
        };
        let staging_dir = parent.join(staging_name);
        if !is_staging_complete(&staging_dir) {
            remove_pending_marker(data_dir);
            if staging_dir.exists() {
                let _ = fs::remove_dir_all(&staging_dir);
            }
            return Ok(None);
        }
        let backup_dir = parent.join(format!("{dir_name}-before-restore-{stamp}"));
        carry_settings(data_dir, &staging_dir);
        swap_stop(data_dir, 3)?;
        rename_with_retry(data_dir, &backup_dir)?;
        swap_stop(data_dir, 1)?;
        rename_with_retry(&staging_dir, data_dir)?;
        swap_stop(data_dir, 2)?;
        remove_pending_marker(&backup_dir);
        return Ok(Some(backup_dir));
    }

    // Case 2: Killed between step 1 and step 2 (`data_dir` was renamed to
    // `<name>-before-restore-<stamp>`, which still holds `restore-pending`).
    // A data folder without its database is still in that gap: something
    // may have made the folder again since, and opening it would show an
    // empty library in place of either one.
    if !is_staging_complete(data_dir)
        && let Some((backup_dir, staging_name)) = find_interrupted_backup(&parent, &dir_name)
    {
        let staging_dir = parent.join(&staging_name);
        move_stray_data_dir(&parent, &dir_name, data_dir)?;
        if is_safe_single_name(&staging_name) && is_staging_complete(&staging_dir) {
            carry_settings(&backup_dir, &staging_dir);
            rename_with_retry(&staging_dir, data_dir)?;
            remove_pending_marker(&backup_dir);
            return Ok(Some(backup_dir));
        } else {
            // Roll back step 1 so the previous data folder is whole again.
            rename_with_retry(&backup_dir, data_dir)?;
            remove_pending_marker(data_dir);
            if is_safe_single_name(&staging_name) && staging_dir.exists() {
                let _ = fs::remove_dir_all(&staging_dir);
            }
            return Ok(None);
        }
    }

    // Case 3: Killed between step 2 and step 3 (`data_dir` is already in place,
    // clean up any leftover `restore-pending` in `<name>-before-restore-*`).
    if data_dir.exists() {
        for (backup_dir, _) in before_restore_markers(&parent, &dir_name) {
            remove_pending_marker(&backup_dir);
        }
    }

    Ok(None)
}

/// Spawns a fresh copy of the current executable with the same command-line
/// arguments.
pub fn restart_self() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    Command::new(exe)
        .args(std::env::args_os().skip(1))
        .spawn()?;
    Ok(())
}

/// Clears the way for a swap rename into `data_dir` when a folder without a
/// database stands there: an empty one is removed, and anything else is
/// moved aside as `<name>-stray-<stamp>` so nothing in it is lost.
fn move_stray_data_dir(parent: &Path, dir_name: &str, data_dir: &Path) -> io::Result<()> {
    if !data_dir.exists() || fs::remove_dir(data_dir).is_ok() {
        return Ok(());
    }
    let stamp = unique_stamp(parent, dir_name);
    let mut aside = parent.join(format!("{dir_name}-stray-{stamp}"));
    let mut n = 2;
    while aside.exists() {
        aside = parent.join(format!("{dir_name}-stray-{stamp}-{n}"));
        n += 1;
    }
    rename_with_retry(data_dir, &aside)
}

/// The images a backup names as left out, which must be exactly as many as
/// its manifest counts, each a valid hash. A backup that left none out has
/// no list.
/// The hashes list `name` holds, which must be exactly as many as the
/// manifest counts, and absent when it counts none.
fn read_missing_list(
    archive: &mut ZipReader<File>,
    name: &str,
    counted: usize,
) -> Result<BTreeSet<String>, RestoreError> {
    if counted == 0 {
        if archive.entries.contains_key(name) {
            return Err(RestoreError::InvalidManifest {
                reason: format!("{name} is there but the manifest counts none"),
            });
        }
        return Ok(BTreeSet::new());
    }
    if !archive.entries.contains_key(name) {
        return Err(RestoreError::InvalidManifest {
            reason: format!("{name} is missing"),
        });
    }
    let bytes = archive.read_entry(name)?;
    let text = String::from_utf8(bytes).map_err(|_| RestoreError::InvalidManifest {
        reason: format!("{name} is not text"),
    })?;
    let mut hashes = BTreeSet::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        if ImageHash::parse(line).is_none() || !hashes.insert(line.to_owned()) {
            return Err(RestoreError::InvalidManifest {
                reason: format!("{name} holds a bad line"),
            });
        }
    }
    if hashes.len() != counted {
        return Err(RestoreError::InvalidManifest {
            reason: format!(
                "{name} names {} files, the manifest {counted}",
                hashes.len()
            ),
        });
    }
    Ok(hashes)
}

/// Every PDF copy the staged notes keep is in the backup, or named as left
/// out when it was made.
fn check_staged_pdfs(
    db_path: &Path,
    extracted: &BTreeSet<String>,
    left_out: &BTreeSet<String>,
) -> Result<(), RestoreError> {
    let conn =
        Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
            RestoreError::CorruptDatabase {
                reason: e.to_string(),
            }
        })?;
    let kept = kept_pdfs_vec(&conn).map_err(|e| RestoreError::CorruptDatabase {
        reason: e.to_string(),
    })?;
    match kept
        .into_iter()
        .find(|hash| !extracted.contains(hash) && !left_out.contains(hash))
    {
        Some(hash) => Err(RestoreError::CorruptDatabase {
            reason: format!("missing PDF file in backup: {hash}"),
        }),
        None => Ok(()),
    }
}

/// Opens a copy of the staged database the way a launch does (migrate, then
/// load the notes and the note left open), so a backup this Flumen can't
/// start from is refused while the live notes are still in place. The copy
/// sits in its own folder inside staging, which is removed afterwards.
fn check_staged_database_opens(staging_dir: &Path) -> Result<(), RestoreError> {
    let check_dir = staging_dir.join(".restore-check");
    let _ = fs::remove_dir_all(&check_dir);
    fs::create_dir(&check_dir).map_err(io_restore_error)?;
    let result = (|| {
        let copy = check_dir.join(DB_NAME);
        fs::copy(staging_dir.join(DB_NAME), &copy).map_err(io_restore_error)?;
        crate::open::open_and_load(&copy)
            .map(drop)
            .map_err(|error| match error {
                crate::OpenError::TooNew { found, supported } => {
                    RestoreError::TooNew { found, supported }
                }
                crate::OpenError::Corrupt { reason } | crate::OpenError::Io { reason } => {
                    RestoreError::CorruptDatabase {
                        reason: format!("this Flumen can't open the backup's notes ({reason})"),
                    }
                }
                crate::OpenError::InUse => RestoreError::Io {
                    reason: "the backup's notes are in use".into(),
                },
            })
    })();
    let _ = fs::remove_dir_all(&check_dir);
    result
}

/// Copies into the restored folder the settings files it should keep from
/// the folder it replaces: the ones a backup never holds, and the ones an
/// older backup made before it held them. A copy that fails leaves that
/// setting at the app's default, which is no reason to stop the restore.
///
/// The kept files are copied afresh each time, so a restore tried again
/// after a failed swap takes them as they are now. `mcp.json` comes over
/// with AI access off: the restored notes, their shared folders, skills and
/// preferences come from the backup, so AI apps reach them only once the
/// person turns access on again.
fn carry_settings(from: &Path, staging_dir: &Path) {
    for name in KEPT_SETTINGS {
        let source = from.join(name);
        let dest = staging_dir.join(name);
        let _ = fs::remove_file(&dest);
        if !source.is_file() {
            continue;
        }
        if name == MCP_SETTINGS {
            if let Some(off) = fs::read(&source).ok().and_then(|b| access_off(&b)) {
                let _ = crate::export::write_atomic(&dest, &off);
            }
        } else {
            let _ = fs::copy(&source, &dest);
        }
    }
    for name in BACKED_UP_SETTINGS {
        let source = from.join(name);
        let dest = staging_dir.join(name);
        if source.is_file() && !dest.exists() {
            let _ = fs::copy(&source, &dest);
        }
    }
}

/// The settings file that says whether AI apps may reach the notes.
const MCP_SETTINGS: &str = "mcp.json";

/// `mcp.json` as it was, but with AI access off. None for a file that isn't
/// a JSON object, which then isn't carried: the app reads a missing file as
/// access off.
fn access_off(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value
        .as_object_mut()?
        .insert("enabled".into(), serde_json::Value::Bool(false));
    serde_json::to_vec_pretty(&value).ok()
}

fn is_staging_complete(staging_dir: &Path) -> bool {
    staging_dir.is_dir() && staging_dir.join(DB_NAME).is_file()
}

/// Every `<name>-before-restore-*` sibling that still holds a marker, newest
/// name first, with the staging folder name the marker names.
fn before_restore_markers(parent: &Path, dir_name: &str) -> Vec<(PathBuf, String)> {
    let prefix = format!("{dir_name}-before-restore-");
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut matches: Vec<(String, PathBuf, String)> = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.starts_with(&prefix) {
            continue;
        }
        let path = entry.path();
        let marker = path.join(RESTORE_PENDING);
        if marker.is_file()
            && let Ok(text) = fs::read_to_string(&marker)
        {
            let staging_name = text.lines().next().unwrap_or("").trim().to_owned();
            matches.push((name, path, staging_name));
        }
    }
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    matches
        .into_iter()
        .map(|(_, path, staging)| (path, staging))
        .collect()
}

fn find_interrupted_backup(parent: &Path, dir_name: &str) -> Option<(PathBuf, String)> {
    before_restore_markers(parent, dir_name).into_iter().next()
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied && attempts < 100 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Removes a restore marker, retrying a transient sharing violation the way
/// `rename_with_retry` does. A missing marker is success.
fn remove_file_with_retry(path: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempts < 100 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Removes `dir`'s `restore-pending` marker. The restore's own outcome is
/// already decided when this runs, so a failure is logged rather than reported
/// as a failed restore: a marker left in a kept-aside folder names a staging
/// folder that is gone, and `has_pending_restore` ignores it.
fn remove_pending_marker(dir: &Path) {
    let marker = dir.join(RESTORE_PENDING);
    if let Err(error) = remove_file_with_retry(&marker) {
        eprintln!(
            "flumen-store: could not remove {}: {error}",
            marker.display()
        );
    }
}

fn validate_entry_names(archive: &ZipReader<File>) -> Result<(), RestoreError> {
    let mut has_manifest = false;
    let mut has_db = false;
    let mut has_legacy_db = false;
    for name in archive.entries.keys() {
        if !is_safe_zip_path(name) {
            return Err(RestoreError::InvalidArchive {
                reason: format!("unsafe path in archive: {name}"),
            });
        }
        if name == MANIFEST_NAME {
            has_manifest = true;
        } else if name == MISSING_IMAGES_NAME
            || name == MISSING_PDFS_NAME
            || name == AI_CHANGES_NAME
            || name == PINS_PREFIX
        {
            continue;
        } else if let Some(pin) = name.strip_prefix(PINS_PREFIX) {
            if !is_pin_name(pin) {
                return Err(RestoreError::InvalidArchive {
                    reason: format!("unexpected entry in archive: {name}"),
                });
            }
        } else if name == DB_NAME {
            has_db = true;
        } else if name == LEGACY_DB_NAME {
            has_legacy_db = true;
        } else if name == IMAGES_PREFIX || name == PDFS_PREFIX || name == SETTINGS_PREFIX {
            continue;
        } else if let Some(settings) = name.strip_prefix(SETTINGS_PREFIX) {
            if !is_safe_single_name(settings) {
                return Err(RestoreError::InvalidArchive {
                    reason: format!("unexpected entry in archive: {name}"),
                });
            }
        } else if let Some(hash_str) = name
            .strip_prefix(IMAGES_PREFIX)
            .or_else(|| name.strip_prefix(PDFS_PREFIX))
        {
            if hash_str.contains('/') || hash_str.is_empty() {
                return Err(RestoreError::InvalidArchive {
                    reason: format!("unexpected entry in archive: {name}"),
                });
            }
            if ImageHash::parse(hash_str).is_none() {
                return Err(RestoreError::BadImageHash {
                    entry: name.clone(),
                });
            }
        } else {
            return Err(RestoreError::InvalidArchive {
                reason: format!("unexpected entry in archive: {name}"),
            });
        }
    }
    if !has_manifest {
        return Err(RestoreError::InvalidManifest {
            reason: "manifest.json is missing".into(),
        });
    }
    if has_db && has_legacy_db {
        return Err(RestoreError::InvalidArchive {
            reason: "the archive holds both flumen.db and focus.db".into(),
        });
    }
    if !has_db && !has_legacy_db {
        return Err(RestoreError::CorruptDatabase {
            reason: "flumen.db is missing".into(),
        });
    }
    Ok(())
}

fn is_safe_zip_path(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
    {
        return false;
    }
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    if trimmed.is_empty()
        || trimmed
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    for component in Path::new(name).components() {
        if !matches!(component, Component::Normal(_)) {
            return false;
        }
    }
    true
}

fn is_safe_single_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

fn read_and_validate_manifest(archive: &mut ZipReader<File>) -> Result<RestoreInfo, RestoreError> {
    let bytes = archive.read_entry(MANIFEST_NAME)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| RestoreError::InvalidManifest {
        reason: "manifest.json is not UTF-8".into(),
    })?;
    let fields = parse_flat_json_object(text).ok_or_else(|| RestoreError::InvalidManifest {
        reason: "manifest.json is not a valid JSON object".into(),
    })?;

    match fields.get("app").map(JsonVal::as_str) {
        Some(Some("flumen" | LEGACY_APP)) => {}
        _ => {
            return Err(RestoreError::InvalidManifest {
                reason: "manifest.json app is not \"flumen\"".into(),
            });
        }
    }
    match fields.get("format").and_then(JsonVal::as_i64) {
        Some(1) => {}
        _ => {
            return Err(RestoreError::InvalidManifest {
                reason: "manifest.json format is not 1".into(),
            });
        }
    }
    let schema = fields
        .get("schema")
        .and_then(JsonVal::as_i64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| RestoreError::InvalidManifest {
            reason: "manifest.json schema is missing or invalid".into(),
        })?;
    let supported = MIGRATIONS.len() as u32;
    if schema == 0 {
        return Err(RestoreError::InvalidManifest {
            reason: "manifest.json schema is 0".into(),
        });
    }
    if schema > supported {
        return Err(RestoreError::TooNew {
            found: schema,
            supported,
        });
    }
    let created_at = fields
        .get("created_at")
        .and_then(JsonVal::as_i64)
        .ok_or_else(|| RestoreError::InvalidManifest {
            reason: "manifest.json created_at is missing".into(),
        })?;
    let spaces = fields
        .get("spaces")
        .and_then(JsonVal::as_i64)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| RestoreError::InvalidManifest {
            reason: "manifest.json spaces is missing".into(),
        })?;
    let images = fields
        .get("images")
        .and_then(JsonVal::as_i64)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| RestoreError::InvalidManifest {
            reason: "manifest.json images is missing".into(),
        })?;
    let count = |key: &str| -> Result<Option<usize>, RestoreError> {
        fields
            .get(key)
            .map(|value| {
                value
                    .as_i64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| RestoreError::InvalidManifest {
                        reason: format!("manifest.json {key} is invalid"),
                    })
            })
            .transpose()
    };
    // Older backups never left an image out, so they have no count.
    let missing_images = count("missing_images")?.unwrap_or(0);
    let missing_pdfs = count("missing_pdfs")?;

    Ok(RestoreInfo {
        schema,
        created_at: Timestamp::from_millis(created_at),
        spaces,
        images,
        missing_images,
        missing_pdfs,
    })
}

fn validate_staged_database(
    db_path: &Path,
    manifest_schema: u32,
    extracted_images: &BTreeSet<String>,
    left_out_images: &BTreeSet<String>,
) -> Result<(), RestoreError> {
    let mut header = [0u8; 16];
    let mut f = File::open(db_path).map_err(io_restore_error)?;
    if f.read_exact(&mut header).is_err() || &header != b"SQLite format 3\0" {
        return Err(RestoreError::CorruptDatabase {
            reason: "flumen.db is not a SQLite database".into(),
        });
    }
    drop(f);

    let conn =
        Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
            RestoreError::CorruptDatabase {
                reason: e.to_string(),
            }
        })?;

    let found: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| RestoreError::CorruptDatabase {
            reason: e.to_string(),
        })?;
    let supported = MIGRATIONS.len() as u32;
    if found > supported {
        return Err(RestoreError::TooNew { found, supported });
    }
    if found == 0 || found != manifest_schema {
        return Err(RestoreError::CorruptDatabase {
            reason: format!(
                "flumen.db schema version {found} does not match manifest {manifest_schema}"
            ),
        });
    }

    let mut stmt =
        conn.prepare("PRAGMA integrity_check")
            .map_err(|e| RestoreError::CorruptDatabase {
                reason: e.to_string(),
            })?;
    let checks: Result<Vec<String>, _> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| RestoreError::CorruptDatabase {
            reason: e.to_string(),
        })?
        .collect();
    let checks = checks.map_err(|e| RestoreError::CorruptDatabase {
        reason: e.to_string(),
    })?;
    if checks != ["ok"] {
        return Err(RestoreError::CorruptDatabase {
            reason: format!("integrity_check failed: {}", checks.join("; ")),
        });
    }
    drop(stmt);

    let fk_problems: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .map_err(|e| RestoreError::CorruptDatabase {
            reason: e.to_string(),
        })?;
    if fk_problems != 0 {
        return Err(RestoreError::CorruptDatabase {
            reason: format!("foreign_key_check found {fk_problems} problems"),
        });
    }

    let has_space_table: bool = conn
        .query_row(
            "SELECT count(*) = 1 FROM sqlite_schema WHERE type = 'table' AND name = 'space'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| RestoreError::CorruptDatabase {
            reason: e.to_string(),
        })?;
    if !has_space_table {
        return Err(RestoreError::CorruptDatabase {
            reason: "flumen.db has no space table".into(),
        });
    }

    if found >= 11 {
        let needed = used_images_vec(&conn).map_err(|e| RestoreError::CorruptDatabase {
            reason: e.to_string(),
        })?;
        // Only the images the backup names as left out when it was made may
        // be absent; any other is a damaged backup.
        for hash in needed {
            if !extracted_images.contains(&hash) && !left_out_images.contains(&hash) {
                return Err(RestoreError::CorruptDatabase {
                    reason: format!("missing image file in backup: {hash}"),
                });
            }
        }
    }

    Ok(())
}

fn split_data_dir(data_dir: &Path) -> Result<(PathBuf, String), RestoreError> {
    split_data_dir_io(data_dir).map_err(io_restore_error)
}

fn split_data_dir_io(data_dir: &Path) -> io::Result<(PathBuf, String)> {
    let abs = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let name = abs
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "data_dir has no folder name"))?
        .to_owned();
    let parent = abs
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "data_dir has no parent"))?
        .to_path_buf();
    Ok((parent, name))
}

fn unique_stamp(parent: &Path, dir_name: &str) -> String {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let days = now_ms.div_euclid(86_400_000) as i32;
    let (year, month, day) = Day::from_days(days).civil();
    let rem = now_ms.rem_euclid(86_400_000);
    let hour = rem / 3_600_000;
    let minute = (rem % 3_600_000) / 60_000;
    let second = (rem % 60_000) / 1_000;
    let base = format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}");
    let candidate_free = |stamp: &str| {
        !parent.join(format!("{dir_name}.restore-{stamp}")).exists()
            && !parent
                .join(format!("{dir_name}-before-restore-{stamp}"))
                .exists()
    };
    if candidate_free(&base) {
        return base;
    }
    for n in 2..10_000 {
        let candidate = format!("{base}-{n}");
        if candidate_free(&candidate) {
            return candidate;
        }
    }
    base
}

fn part_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(".part");
    PathBuf::from(os)
}

/// A `.part` path no other job shares, like `temp_db_path`: the process id
/// and a counter, so a second backup cannot unlink or rename the first's.
fn unique_part_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut os = path.as_os_str().to_owned();
    os.push(format!(
        ".{}-{}.part",
        process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(os)
}

fn write_file_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Writes an entry through to a file while hashing the same bytes with
/// SHA-256, so an image can be checked against its name without ever holding
/// the whole image in memory.
struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finish(self) -> (W, [u8; 32]) {
        (self.inner, self.hasher.finalize().into())
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// An error in the archive's bytes rather than in the disk holding it. The
/// `InvalidData` kind marks it for `stream_restore_error`.
fn invalid_entry(reason: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn stream_restore_error(error: io::Error) -> RestoreError {
    if error.kind() == io::ErrorKind::InvalidData {
        RestoreError::InvalidArchive {
            reason: error.to_string(),
        }
    } else {
        io_restore_error(error)
    }
}

fn io_backup_error(error: io::Error) -> BackupError {
    BackupError::Io {
        reason: error.to_string(),
    }
}

fn sql_backup_error(error: rusqlite::Error) -> BackupError {
    BackupError::Failed {
        reason: error.to_string(),
    }
}

fn io_restore_error(error: io::Error) -> RestoreError {
    RestoreError::Io {
        reason: error.to_string(),
    }
}

// --- Minimal JSON parser for manifest.json ---

enum JsonVal {
    Str(String),
    Int(i64),
}

impl JsonVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s),
            JsonVal::Int(_) => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            JsonVal::Int(n) => Some(*n),
            JsonVal::Str(_) => None,
        }
    }
}

fn parse_flat_json_object(input: &str) -> Option<BTreeMap<String, JsonVal>> {
    let mut bytes = input.trim().as_bytes();
    bytes = bytes.strip_prefix(b"{")?.strip_suffix(b"}")?.trim_ascii();
    let mut map = BTreeMap::new();
    if bytes.is_empty() {
        return Some(map);
    }
    loop {
        bytes = bytes.trim_ascii_start();
        let (key, rest) = parse_json_str(bytes)?;
        bytes = rest
            .trim_ascii_start()
            .strip_prefix(b":")?
            .trim_ascii_start();
        let (val, rest) = if bytes.starts_with(b"\"") {
            let (s, r) = parse_json_str(bytes)?;
            (JsonVal::Str(s), r)
        } else {
            let (n, r) = parse_json_int(bytes)?;
            (JsonVal::Int(n), r)
        };
        map.insert(key, val);
        bytes = rest.trim_ascii_start();
        if bytes.is_empty() {
            break;
        }
        bytes = bytes.strip_prefix(b",")?;
    }
    Some(map)
}

fn parse_json_str(bytes: &[u8]) -> Option<(String, &[u8])> {
    let rest = bytes.strip_prefix(b"\"")?;
    let mut out = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            b'"' => {
                let s = String::from_utf8(out).ok()?;
                return Some((s, &rest[i + 1..]));
            }
            b'\\' => {
                i += 1;
                if i >= rest.len() {
                    return None;
                }
                out.push(match rest[i] {
                    b'"' | b'\\' | b'/' => rest[i],
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    _ => return None,
                });
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    None
}

fn parse_json_int(bytes: &[u8]) -> Option<(i64, &[u8])> {
    let mut len = 0;
    if bytes.first() == Some(&b'-') {
        len += 1;
    }
    while len < bytes.len() && bytes[len].is_ascii_digit() {
        len += 1;
    }
    if len == 0 || (len == 1 && bytes[0] == b'-') {
        return None;
    }
    let text = std::str::from_utf8(&bytes[..len]).ok()?;
    let val = text.parse::<i64>().ok()?;
    Some((val, &bytes[len..]))
}

// --- Small hand-rolled ZIP writer and reader (Stored = 0, Deflated = 8) ---
//
// Zip64 records (APPNOTE 4.5.3) appear only where a value does not fit a
// classic field, so ordinary small backups stay plain zips every tool reads.

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR_SIG: u32 = 0x0605_4b50;
const ZIP64_END_OF_CENTRAL_DIR_SIG: u32 = 0x0606_4b50;
const ZIP64_END_OF_CENTRAL_DIR_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const UTF8_FLAG: u16 = 0x0800;
const VERSION_NEEDED: u16 = 20;
const VERSION_NEEDED_ZIP64: u16 = 45;
/// The largest value a classic 32-bit zip field can hold. Values this big or
/// bigger go in a Zip64 extra field, and the classic field becomes all ones.
const ZIP32_MAX: u64 = 0xFFFF_FFFF;
/// How close a stream's expected size may come to `ZIP32_MAX` before its
/// header reserves Zip64 fields. Deflate grows incompressible data by up to
/// about 0.031%, which is over 1 MiB at the 4 GiB line.
const ZIP64_SOURCE_MARGIN: u64 = 4 << 20;
/// The most an in-memory metadata entry (`manifest.json`) may expand to.
/// Anything larger is refused from the header alone, so a crafted archive
/// cannot make the reader inflate gigabytes into a `Vec`.
const MAX_METADATA_ENTRY: u64 = 1 << 20;
/// The fixed buffer a restore streams entries through, so inflating an entry
/// never allocates more than this at a time.
const STREAM_BUFFER: usize = 64 * 1024;

#[derive(Clone, Copy)]
enum ZipMethod {
    Stored = 0,
    Deflated = 8,
}

struct CentralEntry {
    name: String,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    /// This entry's local header and central record use Zip64 fields. The
    /// reader leaves it false, since it only parses.
    zip64: bool,
}

struct ZipWriter<W: Write + Seek> {
    writer: W,
    entries: Vec<CentralEntry>,
    /// Test-only: write Zip64 records for every entry and the archive end even
    /// though nothing overflows, so the large-archive paths run without 4 GB
    /// of data.
    force_zip64: bool,
}

impl<W: Write + Seek> ZipWriter<W> {
    fn new(writer: W) -> Self {
        Self {
            writer,
            entries: Vec::new(),
            force_zip64: false,
        }
    }

    #[cfg(test)]
    fn new_force_zip64(writer: W) -> Self {
        Self {
            writer,
            entries: Vec::new(),
            force_zip64: true,
        }
    }

    fn write_entry(&mut self, name: &str, data: &[u8], method: ZipMethod) -> io::Result<()> {
        self.write_entry_from_reader(
            name,
            &mut Cursor::new(data),
            method,
            Some(data.len() as u64),
        )
    }

    /// Writes one entry by streaming `source` through the deflater, counting
    /// the CRC and sizes as it goes. The local header is written first with
    /// placeholder sizes and patched by seeking back after the data, so a
    /// multi-gigabyte database never has to sit in memory. `expected_size`
    /// decides up front whether the header needs Zip64 room; a stream that
    /// changes size is refused.
    fn write_entry_from_reader<R: Read>(
        &mut self,
        name: &str,
        source: &mut R,
        method: ZipMethod,
        expected_size: Option<u64>,
    ) -> io::Result<()> {
        let local_header_offset = self.writer.stream_position()?;
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "zip entry name too long"))?;
        let method_code = method as u16;
        // Deflate can grow incompressible data a little, so a source near the
        // 4 GiB line asks for Zip64 before its first byte is read.
        let zip64 = self.force_zip64
            || local_header_offset >= ZIP32_MAX
            || expected_size.is_some_and(|size| size >= ZIP32_MAX - ZIP64_SOURCE_MARGIN);
        let version = if zip64 {
            VERSION_NEEDED_ZIP64
        } else {
            VERSION_NEEDED
        };
        // A Zip64 local header always carries both sizes, in this order. They
        // are placeholders until the stream ends.
        let extra = if zip64 {
            zip64_extra(&[0, 0])
        } else {
            Vec::new()
        };
        let extra_len = u16::try_from(extra.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "zip entry extra too long"))?;
        let (compressed_field, uncompressed_field) =
            if zip64 { (u32::MAX, u32::MAX) } else { (0, 0) };

        let mut header = [0u8; 30];
        header[0..4].copy_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        header[4..6].copy_from_slice(&version.to_le_bytes());
        header[6..8].copy_from_slice(&UTF8_FLAG.to_le_bytes());
        header[8..10].copy_from_slice(&method_code.to_le_bytes());
        header[10..12].copy_from_slice(&0u16.to_le_bytes());
        header[12..14].copy_from_slice(&0x0021u16.to_le_bytes());
        header[18..22].copy_from_slice(&compressed_field.to_le_bytes());
        header[22..26].copy_from_slice(&uncompressed_field.to_le_bytes());
        header[26..28].copy_from_slice(&name_len.to_le_bytes());
        header[28..30].copy_from_slice(&extra_len.to_le_bytes());
        self.writer.write_all(&header)?;
        self.writer.write_all(name_bytes)?;
        let extra_start = self.writer.stream_position()?;
        self.writer.write_all(&extra)?;
        let data_start = self.writer.stream_position()?;

        let mut hasher = crc32fast::Hasher::new();
        let mut uncompressed_size = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        match method {
            ZipMethod::Stored => loop {
                match source.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        hasher.update(&buffer[..read]);
                        uncompressed_size =
                            uncompressed_size.checked_add(read as u64).ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidData, "zip entry is too large")
                            })?;
                        self.writer.write_all(&buffer[..read])?;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            },
            ZipMethod::Deflated => {
                let mut encoder = DeflateEncoder::new(&mut self.writer, Compression::default());
                loop {
                    match source.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            hasher.update(&buffer[..read]);
                            uncompressed_size =
                                uncompressed_size.checked_add(read as u64).ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "zip entry is too large",
                                    )
                                })?;
                            encoder.write_all(&buffer[..read])?;
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error) => return Err(error),
                    }
                }
                encoder.finish()?;
            }
        }
        let data_end = self.writer.stream_position()?;
        let compressed_size = data_end - data_start;
        let crc32 = hasher.finalize();

        if let Some(expected) = expected_size
            && expected != uncompressed_size
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name} changed size while being written"),
            ));
        }
        if !zip64 && (compressed_size >= ZIP32_MAX || uncompressed_size >= ZIP32_MAX) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name} grew past the plain zip limit"),
            ));
        }

        // Patch the header in place. The CRC comes first, then the two classic
        // size fields; a Zip64 local header keeps those all ones and repeats
        // the real sizes in its extra field.
        self.writer
            .seek(SeekFrom::Start(local_header_offset + 14))?;
        self.writer.write_all(&crc32.to_le_bytes())?;
        if zip64 {
            self.writer.write_all(&u32::MAX.to_le_bytes())?;
            self.writer.write_all(&u32::MAX.to_le_bytes())?;
            self.writer.seek(SeekFrom::Start(extra_start + 4))?;
            self.writer.write_all(&uncompressed_size.to_le_bytes())?;
            self.writer.write_all(&compressed_size.to_le_bytes())?;
        } else {
            self.writer
                .write_all(&(compressed_size as u32).to_le_bytes())?;
            self.writer
                .write_all(&(uncompressed_size as u32).to_le_bytes())?;
        }
        self.writer.seek(SeekFrom::Start(data_end))?;

        self.entries.push(CentralEntry {
            name: name.to_owned(),
            method: method_code,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            zip64,
        });
        Ok(())
    }

    fn finish(mut self) -> io::Result<W> {
        let cd_start = self.writer.stream_position()?;
        for entry in &self.entries {
            let name_bytes = entry.name.as_bytes();
            let name_len = u16::try_from(name_bytes.len()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "zip entry name too long")
            })?;
            // The central record lists only the fields set to all ones, in the
            // order uncompressed, compressed, offset.
            let extra = if entry.zip64 {
                zip64_extra(&[
                    entry.uncompressed_size,
                    entry.compressed_size,
                    entry.local_header_offset,
                ])
            } else {
                Vec::new()
            };
            let extra_len = u16::try_from(extra.len()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "zip entry extra too long")
            })?;
            let version = if entry.zip64 {
                VERSION_NEEDED_ZIP64
            } else {
                VERSION_NEEDED
            };
            let (compressed_field, uncompressed_field, offset_field) = if entry.zip64 {
                (u32::MAX, u32::MAX, u32::MAX)
            } else {
                (
                    entry.compressed_size as u32,
                    entry.uncompressed_size as u32,
                    entry.local_header_offset as u32,
                )
            };

            let mut cd = [0u8; 46];
            cd[0..4].copy_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
            cd[4..6].copy_from_slice(&version.to_le_bytes());
            cd[6..8].copy_from_slice(&version.to_le_bytes());
            cd[8..10].copy_from_slice(&UTF8_FLAG.to_le_bytes());
            cd[10..12].copy_from_slice(&entry.method.to_le_bytes());
            cd[12..14].copy_from_slice(&0u16.to_le_bytes());
            cd[14..16].copy_from_slice(&0x0021u16.to_le_bytes());
            cd[16..20].copy_from_slice(&entry.crc32.to_le_bytes());
            cd[20..24].copy_from_slice(&compressed_field.to_le_bytes());
            cd[24..28].copy_from_slice(&uncompressed_field.to_le_bytes());
            cd[28..30].copy_from_slice(&name_len.to_le_bytes());
            cd[30..32].copy_from_slice(&extra_len.to_le_bytes());
            cd[32..34].copy_from_slice(&0u16.to_le_bytes());
            cd[34..36].copy_from_slice(&0u16.to_le_bytes());
            cd[36..38].copy_from_slice(&0u16.to_le_bytes());
            cd[38..42].copy_from_slice(&0u32.to_le_bytes());
            cd[42..46].copy_from_slice(&offset_field.to_le_bytes());
            self.writer.write_all(&cd)?;
            self.writer.write_all(name_bytes)?;
            self.writer.write_all(&extra)?;
        }
        let cd_end = self.writer.stream_position()?;
        let cd_size = cd_end - cd_start;
        let count = self.entries.len() as u64;
        let zip64_end = self.force_zip64
            || count >= u64::from(u16::MAX)
            || cd_size >= ZIP32_MAX
            || cd_start >= ZIP32_MAX;

        if zip64_end {
            let mut record = [0u8; 56];
            record[0..4].copy_from_slice(&ZIP64_END_OF_CENTRAL_DIR_SIG.to_le_bytes());
            // Size of everything after this field: 56 - 12 = 44.
            record[4..12].copy_from_slice(&44u64.to_le_bytes());
            record[12..14].copy_from_slice(&VERSION_NEEDED_ZIP64.to_le_bytes());
            record[14..16].copy_from_slice(&VERSION_NEEDED_ZIP64.to_le_bytes());
            record[16..20].copy_from_slice(&0u32.to_le_bytes());
            record[20..24].copy_from_slice(&0u32.to_le_bytes());
            record[24..32].copy_from_slice(&count.to_le_bytes());
            record[32..40].copy_from_slice(&count.to_le_bytes());
            record[40..48].copy_from_slice(&cd_size.to_le_bytes());
            record[48..56].copy_from_slice(&cd_start.to_le_bytes());
            self.writer.write_all(&record)?;

            let mut locator = [0u8; 20];
            locator[0..4].copy_from_slice(&ZIP64_END_OF_CENTRAL_DIR_LOCATOR_SIG.to_le_bytes());
            locator[4..8].copy_from_slice(&0u32.to_le_bytes());
            locator[8..16].copy_from_slice(&cd_end.to_le_bytes());
            locator[16..20].copy_from_slice(&1u32.to_le_bytes());
            self.writer.write_all(&locator)?;
        }

        // With a Zip64 end record present, the classic fields that could
        // overflow are all ones and readers take the real values from it.
        let (count_field, size_field, offset_field) = if zip64_end {
            (u16::MAX, u32::MAX, u32::MAX)
        } else {
            (count as u16, cd_size as u32, cd_start as u32)
        };
        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(&END_OF_CENTRAL_DIR_SIG.to_le_bytes());
        eocd[4..6].copy_from_slice(&0u16.to_le_bytes());
        eocd[6..8].copy_from_slice(&0u16.to_le_bytes());
        eocd[8..10].copy_from_slice(&count_field.to_le_bytes());
        eocd[10..12].copy_from_slice(&count_field.to_le_bytes());
        eocd[12..16].copy_from_slice(&size_field.to_le_bytes());
        eocd[16..20].copy_from_slice(&offset_field.to_le_bytes());
        eocd[20..22].copy_from_slice(&0u16.to_le_bytes());
        self.writer.write_all(&eocd)?;
        Ok(self.writer)
    }
}

/// Builds a Zip64 extended-information extra field holding `values` as u64s.
/// A local header passes both sizes; a central record passes only the fields
/// whose classic slots are all ones, in the order uncompressed, compressed,
/// local header offset.
fn zip64_extra(values: &[u64]) -> Vec<u8> {
    let mut extra = Vec::with_capacity(4 + values.len() * 8);
    extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
    extra.extend_from_slice(&((values.len() * 8) as u16).to_le_bytes());
    for value in values {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    extra
}

struct ZipReader<R: Read + Seek> {
    reader: R,
    file_len: u64,
    entries: BTreeMap<String, CentralEntry>,
}

impl<R: Read + Seek> ZipReader<R> {
    fn open(mut reader: R) -> Result<Self, RestoreError> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(io_restore_error)?;
        if file_len < 22 {
            return Err(RestoreError::InvalidArchive {
                reason: "file is too short to be a zip archive".into(),
            });
        }
        let search_len = file_len.min(22 + 65_535) as usize;
        reader
            .seek(SeekFrom::End(-(search_len as i64)))
            .map_err(io_restore_error)?;
        let mut tail = vec![0u8; search_len];
        reader.read_exact(&mut tail).map_err(io_restore_error)?;

        let mut eocd_pos = None;
        for i in (0..=search_len - 22).rev() {
            if le32(&tail, i) == END_OF_CENTRAL_DIR_SIG {
                let comment_len = le16(&tail, i + 20) as usize;
                if i + 22 + comment_len == search_len {
                    eocd_pos = Some(i);
                    break;
                }
            }
        }
        let i = eocd_pos.ok_or_else(|| RestoreError::InvalidArchive {
            reason: "end of central directory not found".into(),
        })?;
        let eocd_offset = file_len - search_len as u64 + i as u64;
        let mut total_entries = u64::from(le16(&tail, i + 10));
        let mut cd_size = u64::from(le32(&tail, i + 12));
        let mut cd_offset = u64::from(le32(&tail, i + 16));
        // A saturated classic field means the real count and central directory
        // position are in the Zip64 end record the locator points at, which
        // sits right before the classic end record.
        if (total_entries == u64::from(u16::MAX) || cd_size == ZIP32_MAX || cd_offset == ZIP32_MAX)
            && eocd_offset >= 20
        {
            reader
                .seek(SeekFrom::Start(eocd_offset - 20))
                .map_err(io_restore_error)?;
            let mut locator = [0u8; 20];
            reader.read_exact(&mut locator).map_err(io_restore_error)?;
            if le32(&locator, 0) == ZIP64_END_OF_CENTRAL_DIR_LOCATOR_SIG {
                let record_offset = le64(&locator, 8);
                reader
                    .seek(SeekFrom::Start(record_offset))
                    .map_err(io_restore_error)?;
                let mut record = [0u8; 56];
                reader
                    .read_exact(&mut record)
                    .map_err(|_| RestoreError::InvalidArchive {
                        reason: "truncated zip64 end of central directory".into(),
                    })?;
                if le32(&record, 0) != ZIP64_END_OF_CENTRAL_DIR_SIG {
                    return Err(RestoreError::InvalidArchive {
                        reason: "invalid zip64 end of central directory signature".into(),
                    });
                }
                total_entries = le64(&record, 32);
                cd_size = le64(&record, 40);
                cd_offset = le64(&record, 48);
            }
        }
        let total_entries =
            usize::try_from(total_entries).map_err(|_| RestoreError::InvalidArchive {
                reason: "too many entries in archive".into(),
            })?;
        if cd_offset.saturating_add(cd_size) > file_len {
            return Err(RestoreError::InvalidArchive {
                reason: "central directory extends past end of file".into(),
            });
        }
        let cd_size = usize::try_from(cd_size).map_err(|_| RestoreError::InvalidArchive {
            reason: "central directory is too large".into(),
        })?;

        reader
            .seek(SeekFrom::Start(cd_offset))
            .map_err(io_restore_error)?;
        let mut cd_bytes = vec![0u8; cd_size];
        reader.read_exact(&mut cd_bytes).map_err(io_restore_error)?;

        let mut entries = BTreeMap::new();
        let mut pos = 0usize;
        for _ in 0..total_entries {
            if pos + 46 > cd_bytes.len() {
                return Err(RestoreError::InvalidArchive {
                    reason: "truncated central directory header".into(),
                });
            }
            let sig = le32(&cd_bytes, pos);
            if sig != CENTRAL_DIR_HEADER_SIG {
                return Err(RestoreError::InvalidArchive {
                    reason: "invalid central directory signature".into(),
                });
            }
            let method = le16(&cd_bytes, pos + 10);
            let crc32 = le32(&cd_bytes, pos + 16);
            let mut compressed_size = le32(&cd_bytes, pos + 20) as u64;
            let mut uncompressed_size = le32(&cd_bytes, pos + 24) as u64;
            let name_len = le16(&cd_bytes, pos + 28) as usize;
            let extra_len = le16(&cd_bytes, pos + 30) as usize;
            let comment_len = le16(&cd_bytes, pos + 32) as usize;
            let mut local_header_offset = le32(&cd_bytes, pos + 42) as u64;

            let name_end = pos + 46 + name_len;
            let extra_end = name_end + extra_len;
            let entry_end = extra_end + comment_len;
            if entry_end > cd_bytes.len() {
                return Err(RestoreError::InvalidArchive {
                    reason: "truncated central directory entry".into(),
                });
            }
            let name = std::str::from_utf8(&cd_bytes[pos + 46..name_end])
                .map_err(|_| RestoreError::InvalidArchive {
                    reason: "entry name is not UTF-8".into(),
                })?
                .to_owned();
            parse_zip64_extra(
                &cd_bytes[name_end..extra_end],
                &mut uncompressed_size,
                &mut compressed_size,
                &mut local_header_offset,
            );
            if entries
                .insert(
                    name.clone(),
                    CentralEntry {
                        name: name.clone(),
                        method,
                        crc32,
                        compressed_size,
                        uncompressed_size,
                        local_header_offset,
                        zip64: false,
                    },
                )
                .is_some()
            {
                return Err(RestoreError::InvalidArchive {
                    reason: format!("duplicate entry in archive: {name}"),
                });
            }
            pos = entry_end;
        }

        Ok(Self {
            reader,
            file_len,
            entries,
        })
    }

    /// Reads one small metadata entry into memory. Only `manifest.json` uses
    /// this; archive entries that may be large (the database and images)
    /// stream through `read_entry_to` instead.
    fn read_entry(&mut self, name: &str) -> Result<Vec<u8>, RestoreError> {
        let declared = self
            .entries
            .get(name)
            .ok_or_else(|| RestoreError::InvalidArchive {
                reason: format!("missing entry: {name}"),
            })?
            .uncompressed_size;
        // Refuse from the header alone, before inflating anything: a crafted
        // manifest could otherwise ask this process to hold gigabytes.
        if declared > MAX_METADATA_ENTRY {
            return Err(RestoreError::InvalidArchive {
                reason: format!(
                    "entry {name} declares {declared} bytes, more than the \
                     {MAX_METADATA_ENTRY} a metadata entry may use"
                ),
            });
        }
        let mut out = Vec::with_capacity(usize::try_from(declared).unwrap_or(0));
        self.read_entry_to(name, &mut out)
            .map_err(stream_restore_error)?;
        Ok(out)
    }

    /// Streams one entry into `out`, hashing and checking it on the way. The
    /// inflater uses a fixed buffer, so even a header that declares gigabytes
    /// cannot make this allocate them; the declared size is enforced as an
    /// upper bound and the CRC32 and size are verified at the end. Every
    /// position comes from the archive's headers, so each is checked to stay
    /// inside the file before it is used.
    fn read_entry_to(&mut self, name: &str, out: &mut impl Write) -> io::Result<u64> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| invalid_entry(format!("missing entry: {name}")))?;
        let method = entry.method;
        let expected_crc = entry.crc32;
        let compressed_size = entry.compressed_size;
        let uncompressed_size = entry.uncompressed_size;
        let offset = entry.local_header_offset;
        let file_len = self.file_len;

        let header_end = offset.checked_add(30).ok_or_else(|| {
            invalid_entry(format!("local header offset for {name} is out of range"))
        })?;
        if header_end > file_len {
            return Err(invalid_entry(format!(
                "local header for {name} is past the end of the file"
            )));
        }
        self.reader
            .seek(SeekFrom::Start(offset))
            .map_err(|error| io::Error::new(error.kind(), format!("seeking to {name}: {error}")))?;
        let mut local = [0u8; 30];
        self.reader
            .read_exact(&mut local)
            .map_err(|_| invalid_entry(format!("truncated local header for {name}")))?;
        if le32(&local, 0) != LOCAL_FILE_HEADER_SIG {
            return Err(invalid_entry(format!(
                "invalid local header signature for {name}"
            )));
        }
        let local_name_len = u64::from(le16(&local, 26));
        let local_extra_len = u64::from(le16(&local, 28));
        let data_start = header_end
            .checked_add(local_name_len)
            .and_then(|start| start.checked_add(local_extra_len))
            .ok_or_else(|| invalid_entry(format!("local header for {name} is out of range")))?;
        if data_start > file_len {
            return Err(invalid_entry(format!(
                "local header for {name} is past the end of the file"
            )));
        }
        // A header that claims more payload than the file holds can never be
        // read to its end.
        if compressed_size > file_len - data_start {
            return Err(invalid_entry(format!(
                "entry payload for {name} extends past the end of the file"
            )));
        }
        self.reader
            .seek(SeekFrom::Start(data_start))
            .map_err(|error| {
                io::Error::new(error.kind(), format!("seeking to {name}'s data: {error}"))
            })?;

        let mut hasher = crc32fast::Hasher::new();
        let mut written = 0u64;
        let mut buffer = [0u8; STREAM_BUFFER];
        match method {
            0 => {
                if uncompressed_size != compressed_size {
                    return Err(invalid_entry(format!("size mismatch for {name}")));
                }
                let mut source = (&mut self.reader).take(compressed_size);
                loop {
                    let read = match source.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => read,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(error),
                    };
                    written = written
                        .checked_add(read as u64)
                        .ok_or_else(|| invalid_entry(format!("entry {name} is too large")))?;
                    out.write_all(&buffer[..read])?;
                    hasher.update(&buffer[..read]);
                }
                if written != compressed_size {
                    return Err(invalid_entry(format!("truncated entry payload for {name}")));
                }
            }
            8 => {
                let mut decoder = DeflateDecoder::new((&mut self.reader).take(compressed_size));
                loop {
                    let read = match decoder.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => read,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => {
                            return Err(invalid_entry(format!(
                                "corrupt deflate stream in {name}: {error}"
                            )));
                        }
                    };
                    written = written
                        .checked_add(read as u64)
                        .ok_or_else(|| invalid_entry(format!("entry {name} is too large")))?;
                    // Check before writing, so an oversized stream is refused
                    // without ever growing the output past its declared size.
                    if written > uncompressed_size {
                        return Err(invalid_entry(format!(
                            "entry {name} expands past its declared size"
                        )));
                    }
                    hasher.update(&buffer[..read]);
                    out.write_all(&buffer[..read])?;
                }
            }
            other => {
                return Err(invalid_entry(format!(
                    "unsupported compression method {other} for {name}"
                )));
            }
        }

        if written != uncompressed_size {
            return Err(invalid_entry(format!("size mismatch for {name}")));
        }
        if hasher.finalize() != expected_crc {
            return Err(invalid_entry(format!("crc32 mismatch for {name}")));
        }
        Ok(written)
    }
}

fn parse_zip64_extra(
    mut extra: &[u8],
    uncompressed: &mut u64,
    compressed: &mut u64,
    offset: &mut u64,
) {
    while extra.len() >= 4 {
        let id = le16(extra, 0);
        let len = le16(extra, 2) as usize;
        extra = &extra[4..];
        if extra.len() < len {
            break;
        }
        let mut field = &extra[..len];
        extra = &extra[len..];
        if id == 0x0001 {
            if *uncompressed == 0xFFFF_FFFF && field.len() >= 8 {
                *uncompressed = le64(field, 0);
                field = &field[8..];
            }
            if *compressed == 0xFFFF_FFFF && field.len() >= 8 {
                *compressed = le64(field, 0);
                field = &field[8..];
            }
            if *offset == 0xFFFF_FFFF && field.len() >= 8 {
                *offset = le64(field, 0);
            }
        }
    }
}

/// The little-endian numbers in a zip header, `at` bytes in. Each caller
/// checks first that the bytes are there, as the format's fixed sizes let it.
fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    let mut le = [0u8; 8];
    le.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(le)
}

#[cfg(test)]
#[path = "backup_failure_tests.rs"]
mod failure_tests;

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake};
    use std::thread;

    use flumen_model::{
        Block, BlockId, BlockKind, BoxId, CaptureFrom, Change, CodeLang, Companion, Day,
        HeadingLevel, Hotkey, IconOffset, Image, ImageFit, ImageWidth, InkAnchor, InkColor,
        InkWidth, Layout, Library, Mark, MarkSpan, Marks, MonitorKey, OrderKey, Page, Persist,
        Prefs, SpaceId, Stroke, StrokeId, TagName, TextBox, Timestamp, Viewport,
    };
    use image::{DynamicImage, ImageFormat, RgbImage};

    use super::*;
    use crate::{Hit, HitAt, ImageStore, start};

    struct Unpark(thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Arc::new(Unpark(thread::current())).into();
        let mut cx = Context::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
            thread::park();
        }
    }

    /// Backups and restore preparations share one process-wide job slot, so
    /// these tests must not run at the same time.
    fn exclusive() -> std::sync::MutexGuard<'static, ()> {
        crate::test_lock::exclusive()
    }

    fn sample_png(seed: u8, width: u32, height: u32) -> Vec<u8> {
        let pixels = RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([seed.wrapping_add(x as u8), seed.wrapping_add(y as u8), seed])
        });
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(pixels)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn put_image(store: &ImageStore, seed: u8, w: u32, h: u32) -> (Image, Vec<u8>) {
        let bytes = sample_png(seed, w, h);
        let img = store.put(&bytes).unwrap();
        (img, bytes)
    }

    fn dump_all_tables(db_path: &Path) -> BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
        let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_schema
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
                 ORDER BY name",
            )
            .unwrap();
        let tables: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut all = BTreeMap::new();
        for table in tables {
            let mut q = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let col_count = q.column_count();
            let mut rows: Vec<Vec<rusqlite::types::Value>> = q
                .query_map([], |row| {
                    let mut vals = Vec::with_capacity(col_count);
                    for i in 0..col_count {
                        vals.push(row.get(i)?);
                    }
                    Ok(vals)
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            // FTS shadow tables have no rowid, so sort every table's rows by
            // their full contents to compare the same rows regardless of
            // the order SQLite returns them in.
            rows.sort_by_key(|row| format!("{row:?}"));
            all.insert(table, rows);
        }
        all
    }

    #[test]
    fn backup_then_restore_round_trips_every_table_images_and_fts_search() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("Flumen");
        let store = ImageStore::new(src_dir.join("images"));
        let (img_pages, bytes_pages) = put_image(&store, 11, 64, 48);
        let (img_canvas, bytes_canvas) = put_image(&store, 22, 80, 60);
        let (img_trash, bytes_trash) = put_image(&store, 33, 32, 32);
        let (img_orphan, _) = put_image(&store, 44, 16, 16);

        let (writer, snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));

        // 1. Active Pages Space with text, checklist, card, code, image, strokes, and tag.
        let pages = library.create_space(Layout::Pages, t(2_000));
        library.rename_space(pages, "Field Notes", t(2_100));
        library.set_favorite(pages, true).unwrap();
        let _tag_work = library
            .tag_space(pages, &TagName::parse("Work").unwrap(), t(2_200))
            .unwrap();

        let mut sink = writer.clone();
        let id_bytes = |last: u8| {
            let mut b = [0u8; 16];
            b[0] = 0x42;
            b[15] = last;
            b
        };
        let b_check = Block::from_stored(
            BlockId::from_bytes(&id_bytes(2)).unwrap(),
            pages,
            None,
            OrderKey::from_bytes(vec![0x81]).unwrap(),
            BlockKind::Check { done: false },
            "pack binoculars".into(),
            Marks::from_spans("pack binoculars", &[]).unwrap(),
            Some(t(2_300)),
        )
        .unwrap();
        let b_code = Block::from_stored(
            BlockId::from_bytes(&id_bytes(3)).unwrap(),
            pages,
            None,
            OrderKey::from_bytes(vec![0x82]).unwrap(),
            BlockKind::Code(CodeLang::Rust),
            "fn observe() {}".into(),
            Marks::from_spans("fn observe() {}", &[]).unwrap(),
            Some(t(2_400)),
        )
        .unwrap();
        let b_card = Block::from_stored(
            BlockId::from_bytes(&id_bytes(4)).unwrap(),
            pages,
            None,
            OrderKey::from_bytes(vec![0x83]).unwrap(),
            BlockKind::Card,
            "Peregrine falcon speed?\nOver 300 km/h".into(),
            Marks::from_spans(
                "Peregrine falcon speed?\nOver 300 km/h",
                &[MarkSpan {
                    start: 0,
                    end: 9,
                    mark: Mark::Bold,
                }],
            )
            .unwrap(),
            Some(t(2_500)),
        )
        .unwrap();
        let b_img_pages = Block::from_stored(
            BlockId::from_bytes(&id_bytes(5)).unwrap(),
            pages,
            None,
            OrderKey::from_bytes(vec![0x84]).unwrap(),
            BlockKind::Image {
                image: img_pages,
                fit: ImageFit::Own(ImageWidth::from_stored(320).unwrap()),
            },
            String::new(),
            Marks::from_spans("", &[]).unwrap(),
            Some(t(2_600)),
        )
        .unwrap();
        let stroke_pages = Stroke::from_stored(
            StrokeId::from_bytes(&id_bytes(20)).unwrap(),
            pages,
            InkAnchor::Text {
                block: b_check.id(),
                at: 0,
            },
            InkWidth::Medium,
            InkColor::Red,
            0,
            vec![[1.0, 2.0], [15.5, 24.25]],
        )
        .unwrap();
        sink.persist(vec![
            Change::Block(b_check),
            Change::Block(b_code),
            Change::Block(b_card),
            Change::Block(b_img_pages),
            Change::Stroke(stroke_pages),
        ]);

        // 2. Active Canvas Space with text box, image box, canvas stroke, and view.
        let canvas = library.create_space(Layout::Canvas, t(3_000));
        library.rename_space(canvas, "Sketch Board", t(3_100));
        let box_text = TextBox::from_stored(
            BoxId::from_bytes(&id_bytes(30)).unwrap(),
            canvas,
            [40.0, 60.0],
            320.0,
            0,
        )
        .unwrap();
        let box_img = TextBox::from_stored(
            BoxId::from_bytes(&id_bytes(31)).unwrap(),
            canvas,
            [420.0, 60.0],
            240.0,
            1,
        )
        .unwrap();
        let b_canvas_text = Block::from_stored(
            BlockId::from_bytes(&id_bytes(32)).unwrap(),
            canvas,
            Some(box_text.id()),
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Heading(HeadingLevel::Two),
            "Migration map".into(),
            Marks::from_spans("Migration map", &[]).unwrap(),
            Some(t(3_200)),
        )
        .unwrap();
        let b_canvas_img = Block::from_stored(
            BlockId::from_bytes(&id_bytes(33)).unwrap(),
            canvas,
            Some(box_img.id()),
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Image {
                image: img_canvas,
                fit: ImageFit::Box,
            },
            String::new(),
            Marks::from_spans("", &[]).unwrap(),
            Some(t(3_300)),
        )
        .unwrap();
        let stroke_canvas = Stroke::from_stored(
            StrokeId::from_bytes(&id_bytes(34)).unwrap(),
            canvas,
            InkAnchor::Canvas {
                origin: [100.0, 200.0],
            },
            InkWidth::Bold,
            InkColor::Blue,
            0,
            vec![[0.0, 0.0], [50.0, 75.0]],
        )
        .unwrap();
        sink.persist(vec![
            Change::TextBox(box_text),
            Change::TextBox(box_img),
            Change::Block(b_canvas_text),
            Change::Block(b_canvas_img),
            Change::Stroke(stroke_canvas),
            Change::View {
                space: canvas,
                view: Viewport::new([-20.0, 15.0], 1.5).unwrap(),
            },
        ]);

        // 3. Trashed Space holding an image block.
        let trashed = library.create_space(Layout::Pages, t(4_000));
        library.rename_space(trashed, "Archived Photos", t(4_100));
        let b_img_trash = Block::from_stored(
            BlockId::from_bytes(&id_bytes(40)).unwrap(),
            trashed,
            None,
            OrderKey::from_bytes(vec![0x90]).unwrap(),
            BlockKind::Image {
                image: img_trash,
                fit: ImageFit::Own(ImageWidth::from_stored(200).unwrap()),
            },
            String::new(),
            Marks::from_spans("", &[]).unwrap(),
            Some(t(4_200)),
        )
        .unwrap();
        sink.persist(vec![Change::Block(b_img_trash)]);
        library.trash_space(trashed, t(4_300));

        // 4. Inbox capture, task, link, timer, prefs, companion, icon place, draft.
        library.capture("quick astronomy note", CaptureFrom::Draft, t(5_000));
        let task = library
            .add_task(
                "Calibrate telescope",
                Day::from_civil(2026, 11, 14),
                t(5_100),
            )
            .unwrap();
        library.link_task(task, pages);
        let _ = library.focus_on_task(task, t(5_300));
        let _ = library.pause_timer(t(5_900));
        library.set_prefs(Prefs::new(30, 5, 20, 4, 15, true, false).unwrap());
        library.set_capture_draft("unsent line");
        library.set_companion(Companion::new(
            true,
            false,
            Hotkey::parse("Ctrl+Alt+N").unwrap(),
        ));
        library.place_icon(
            MonitorKey::new(r"\\.\DISPLAY1").unwrap(),
            IconOffset::new(240, 680).unwrap(),
            t(6_000),
        );
        library.navigate(Page::Spaces);
        writer.flush(Duration::from_secs(5)).unwrap();

        // Take backup while Writer is open.
        let zip_path = temp
            .path()
            .join(default_backup_name(Day::from_civil(2026, 11, 14).unwrap()));
        assert_eq!(
            zip_path.file_name().unwrap().to_str().unwrap(),
            "Flumen backup 2026-11-14.zip"
        );
        fs::write(&zip_path, b"an older backup in the chosen name").unwrap();
        // Versions of the changed notes first, so closing the writer below
        // keeps none the backup lacks.
        writer.keep_versions();
        let summary = writer.backup(&src_dir, &zip_path, t(7_000)).unwrap();
        assert_eq!(
            summary.spaces, 3,
            "three user Spaces (2 active + 1 trashed)"
        );
        assert_eq!(
            summary.images, 3,
            "only the 3 referenced images are backed up, not the orphan"
        );
        assert_eq!(summary.bytes, fs::metadata(&zip_path).unwrap().len());
        let leftover_parts: Vec<String> = fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.contains("Flumen backup 2026-11-14.zip.") && name.ends_with(".part")
            })
            .collect();
        assert!(
            leftover_parts.is_empty(),
            "the .part file was renamed into place: {leftover_parts:?}"
        );

        let info = read_backup_info(&zip_path).unwrap();
        assert_eq!(
            info,
            RestoreInfo {
                schema: MIGRATIONS.len() as u32,
                created_at: t(7_000),
                spaces: 3,
                images: 3,
                missing_images: 0,
                missing_pdfs: Some(0),
            }
        );

        drop((library, sink, writer));
        let expected_tables = dump_all_tables(&src_dir.join("flumen.db"));

        // Restore into a fresh folder.
        let dst_dir = temp.path().join("RestoredFlumen");
        let prepared = prepare_restore(&zip_path, &dst_dir).unwrap();
        assert_eq!(prepared, info);
        assert!(has_pending_restore(&dst_dir));

        let swapped = finish_pending_restore(&dst_dir).unwrap();
        assert!(swapped.is_some(), "the pending restore swapped into place");
        assert!(!has_pending_restore(&dst_dir));

        // Every table's rows in the restored database equal the source database's.
        let restored_tables = dump_all_tables(&dst_dir.join("flumen.db"));
        assert_eq!(restored_tables, expected_tables);

        // Referenced images are byte-equal, and the orphan image was not included.
        for (img, expected_bytes) in [
            (img_pages, &bytes_pages),
            (img_canvas, &bytes_canvas),
            (img_trash, &bytes_trash),
        ] {
            let path = dst_dir.join("images").join(img.hash.to_hex());
            assert_eq!(&fs::read(&path).unwrap(), expected_bytes);
        }
        assert!(
            !dst_dir
                .join("images")
                .join(img_orphan.hash.to_hex())
                .exists(),
            "orphan image was excluded from backup"
        );

        // Reopen the restored database and verify FTS search works across blocks, Spaces, tasks, and tags.
        let (restored_writer, _) = start(dst_dir.join("flumen.db")).wait().unwrap();
        let hits = block_on(restored_writer.search("Peregrine", 10)).unwrap();
        assert_eq!(hits.len(), 1);
        let expected_card_id = BlockId::from_bytes(&id_bytes(4)).unwrap();
        assert!(matches!(
            hits[0],
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            } if space == pages && block == expected_card_id
        ));

        let inbox_hits = block_on(restored_writer.search("astronomy", 10)).unwrap();
        assert_eq!(inbox_hits.len(), 1);
        assert!(matches!(
            inbox_hits[0],
            Hit::Space {
                space,
                at: HitAt::Block(_),
                ..
            } if space == SpaceId::INBOX
        ));

        let task_hits = block_on(restored_writer.search("telescope", 10)).unwrap();
        assert_eq!(task_hits.len(), 1);
        assert!(matches!(task_hits[0], Hit::Task { task: t_id, .. } if t_id == task));

        let tag_hits = block_on(restored_writer.search("#Work binoculars", 10)).unwrap();
        assert_eq!(tag_hits.len(), 1);
        let expected_check_id = BlockId::from_bytes(&id_bytes(2)).unwrap();
        assert!(matches!(
            tag_hits[0],
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            } if space == pages && block == expected_check_id
        ));
    }

    #[test]
    fn backup_commits_uncommitted_batches_before_copying_the_database() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("Flumen");
        let store = ImageStore::new(src_dir.join("images"));
        let (img, img_bytes) = put_image(&store, 77, 40, 30);

        let (writer, snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        writer.set_window(Duration::from_secs(3600));
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));

        let space = library.create_space(Layout::Pages, t(2_000));
        library.rename_space(space, "Unflushed Space", t(2_100));
        let mut sink = writer.clone();
        let mut id = [0u8; 16];
        id[0] = 0x55;
        id[15] = 1;
        let unflushed_img_block = Block::from_stored(
            BlockId::from_bytes(&id).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![0x90]).unwrap(),
            BlockKind::Image {
                image: img,
                fit: ImageFit::Own(ImageWidth::from_stored(64).unwrap()),
            },
            String::new(),
            Marks::from_spans("", &[]).unwrap(),
            Some(t(2_200)),
        )
        .unwrap();
        sink.persist(vec![Change::Block(unflushed_img_block)]);

        assert!(
            writer.batches_sent() > writer.batches_committed(),
            "batches are still waiting in memory before backup"
        );

        let zip_path = temp.path().join("unflushed.zip");
        let summary = writer.backup(&src_dir, &zip_path, t(3_000)).unwrap();
        assert_eq!(
            writer.batches_committed(),
            writer.batches_sent(),
            "backup committed the pending batches first"
        );
        assert_eq!(summary.spaces, 1);
        assert_eq!(summary.images, 1);
        drop((library, sink, writer));

        let dst_dir = temp.path().join("Restored");
        prepare_restore(&zip_path, &dst_dir).unwrap();
        finish_pending_restore(&dst_dir).unwrap();
        let (_, restored) = start(dst_dir.join("flumen.db")).wait().unwrap();
        let found = restored
            .spaces
            .iter()
            .find(|s| s.id() == space)
            .expect("unflushed Space is in the backup");
        assert_eq!(found.title().map(|t| t.as_str()), Some("Unflushed Space"));
        assert_eq!(
            fs::read(dst_dir.join("images").join(img.hash.to_hex())).unwrap(),
            img_bytes
        );
    }

    #[test]
    fn a_backup_keeps_the_settings_files_and_a_restore_keeps_this_computers_ai_access() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("Flumen");
        let (writer, _snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        fs::write(src_dir.join("appearance.json"), b"backed-up look").unwrap();
        fs::write(src_dir.join("drawing.json"), b"backed-up pens").unwrap();
        fs::write(src_dir.join("mcp.json"), b"backed-up AI access").unwrap();
        let zip_path = temp.path().join("settings.zip");
        writer
            .backup(&src_dir, &zip_path, Timestamp::from_millis(5_000))
            .unwrap();
        drop(writer);

        let archive = ZipReader::open(File::open(&zip_path).unwrap()).unwrap();
        let settings: Vec<&str> = archive
            .entries
            .keys()
            .filter_map(|name| name.strip_prefix(SETTINGS_PREFIX))
            .collect();
        assert_eq!(settings, ["appearance.json", "drawing.json"]);
        drop(archive);

        // A backup made elsewhere can't carry AI access in: a crafted
        // `settings/mcp.json`, and a settings file a later version keeps,
        // are taken as an archive yet never written.
        let mut archive = ZipReader::open(File::open(&zip_path).unwrap()).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let names: Vec<String> = archive.entries.keys().cloned().collect();
        for name in names {
            let mut bytes = Vec::new();
            archive.read_entry_to(&name, &mut bytes).unwrap();
            entries.push((name, bytes));
        }
        drop(archive);
        entries.push(("settings/mcp.json".into(), b"crafted AI access".to_vec()));
        entries.push(("settings/later.json".into(), b"later".to_vec()));
        let crafted = temp.path().join("crafted.zip");
        let borrowed: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        write_custom_zip(&crafted, &borrowed);

        // The folder the restore replaces has its own settings: the backup's
        // win, AI access stays this computer's, and one the backup lacks stays.
        let dst_dir = temp.path().join("Restored");
        fs::create_dir_all(&dst_dir).unwrap();
        fs::write(dst_dir.join("appearance.json"), b"replaced look").unwrap();
        fs::write(dst_dir.join("companion.json"), b"kept bar").unwrap();
        fs::write(
            dst_dir.join("mcp.json"),
            br#"{"enabled":true,"notes_access":"read_write"}"#,
        )
        .unwrap();
        fs::write(dst_dir.join("ai-models.json"), b"kept models").unwrap();
        prepare_restore(&crafted, &dst_dir).unwrap();
        // The app may still write its settings before it restarts.
        fs::write(dst_dir.join("drawing.json"), b"replaced pens").unwrap();
        assert!(finish_pending_restore(&dst_dir).unwrap().is_some());

        let read = |name: &str| fs::read_to_string(dst_dir.join(name)).unwrap();
        assert_eq!(read("appearance.json"), "backed-up look");
        assert_eq!(read("drawing.json"), "backed-up pens");
        assert_eq!(read("companion.json"), "kept bar");
        // This computer's AI settings stay, with access off until the
        // person turns it on for the restored notes.
        let mcp: serde_json::Value = serde_json::from_str(&read("mcp.json")).unwrap();
        assert_eq!(mcp["enabled"], false);
        assert_eq!(mcp["notes_access"], "read_write");
        assert_eq!(read("ai-models.json"), "kept models");
        assert!(!dst_dir.join("later.json").exists());
    }

    #[test]
    fn a_failed_backup_copy_leaves_no_temporary_database_or_zip() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("Flumen");
        let (writer, _snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        // SQLite names its file by the resolved path, and the temp folder of a
        // Mac is behind a link.
        #[cfg(target_os = "macos")]
        let src_dir = src_dir.canonicalize().unwrap();
        let zip_path = temp.path().join("Flumen backup.zip");
        let prefix = format!("flumen-backup-{}-", process::id());
        let temp_dbs = || -> Vec<String> {
            fs::read_dir(std::env::temp_dir())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(&prefix) && name.ends_with(".db"))
                .collect()
        };
        let before = temp_dbs();
        let fault = inject::arm(&src_dir.join("flumen.db"), inject::Fault::Copy);
        let error = writer
            .backup(&src_dir, &zip_path, Timestamp::from_millis(9_000))
            .unwrap_err();
        assert!(matches!(error, BackupError::Failed { .. }), "{error:?}");
        assert!(!fault.pending(), "the fault fired");
        assert_eq!(
            temp_dbs(),
            before,
            "the failed copy's temporary database was removed"
        );
        assert!(!zip_path.exists(), "no backup zip was written");
        drop(writer);
    }

    #[test]
    fn cancel_restore_removes_the_marker_and_staging_folder_and_leaves_the_data() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("Source");
        let (writer, snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));
        library.create_space(Layout::Pages, t(2_000));
        writer.flush(Duration::from_secs(2)).unwrap();
        let zip_path = temp.path().join("backup.zip");
        writer.backup(&src_dir, &zip_path, t(3_000)).unwrap();
        drop((library, writer));

        let live = temp.path().join("Live");
        fs::create_dir_all(&live).unwrap();
        fs::write(live.join("sentinel.txt"), b"keep me").unwrap();
        prepare_restore(&zip_path, &live).unwrap();
        assert!(has_pending_restore(&live));
        let staging_name = fs::read_to_string(live.join(RESTORE_PENDING)).unwrap();
        let staging_dir = temp.path().join(staging_name.trim());
        assert!(staging_dir.is_dir());

        cancel_restore(&live).unwrap();
        assert!(!has_pending_restore(&live));
        assert!(!staging_dir.exists(), "the staging folder is gone");
        assert_eq!(fs::read(live.join("sentinel.txt")).unwrap(), b"keep me");
        assert_eq!(
            finish_pending_restore(&live).unwrap(),
            None,
            "the next launch finds nothing to restore"
        );
        cancel_restore(&live).unwrap();
    }

    fn write_custom_zip(path: &Path, entries: &[(&str, &[u8])]) {
        write_custom_zip_with(path, entries, false);
    }

    fn write_custom_zip_with(path: &Path, entries: &[(&str, &[u8])], force_zip64: bool) {
        let file = File::create(path).unwrap();
        let mut zip = if force_zip64 {
            ZipWriter::new_force_zip64(file)
        } else {
            ZipWriter::new(file)
        };
        for &(name, data) in entries {
            zip.write_entry(name, data, ZipMethod::Stored).unwrap();
        }
        zip.finish().unwrap();
    }

    /// The byte offset of `name`'s central record in a plain zip our writer
    /// made.
    fn central_record(bytes: &[u8], name: &str) -> usize {
        let eocd = bytes.len() - 22;
        assert_eq!(
            u32::from_le_bytes(bytes[eocd..eocd + 4].try_into().unwrap()),
            END_OF_CENTRAL_DIR_SIG
        );
        let mut pos = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        let end =
            pos + u32::from_le_bytes(bytes[eocd + 12..eocd + 16].try_into().unwrap()) as usize;
        while pos < end {
            assert_eq!(
                u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()),
                CENTRAL_DIR_HEADER_SIG
            );
            let name_len =
                u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
            let comment_len =
                u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
            if &bytes[pos + 46..pos + 46 + name_len] == name.as_bytes() {
                return pos;
            }
            pos += 46 + name_len + extra_len + comment_len;
        }
        panic!("no central record for {name}");
    }

    /// The first central record's offset, used for a forced-Zip64 archive whose
    /// classic end record has no usable offset.
    fn first_central_record(bytes: &[u8]) -> usize {
        bytes
            .windows(4)
            .position(|window| window == CENTRAL_DIR_HEADER_SIG.to_le_bytes())
            .expect("a central directory record")
    }

    /// The manual interop check copies an archive out of the test, so the
    /// temporary folder does not take it away.
    fn keep_for_interop(path: &Path, file_name: &str) {
        if let Ok(dir) = std::env::var("FLUMEN_ZIP64_INTEROP_DIR") {
            fs::create_dir_all(&dir).unwrap();
            fs::copy(path, Path::new(&dir).join(file_name)).unwrap();
        }
    }

    #[test]
    fn zip_writer_round_trips_more_than_65535_tiny_entries() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("many_entries.zip");
        const COUNT: u32 = 65_536;
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        for i in 0..COUNT {
            let name = format!("e/{i:05}.bin");
            zip.write_entry(&name, &[(i % 251) as u8], ZipMethod::Stored)
                .unwrap();
        }
        zip.finish().unwrap();
        keep_for_interop(&path, "many_entries.zip");

        // The entry count no longer fits the classic end record, so it moved
        // into a Zip64 end record with a locator before the classic one.
        let bytes = fs::read(&path).unwrap();
        let eocd = &bytes[bytes.len() - 22..];
        assert_eq!(
            u16::from_le_bytes(eocd[10..12].try_into().unwrap()),
            u16::MAX,
            "the classic entry count field is saturated"
        );
        assert!(
            bytes.windows(4).any(|w| w == b"PK\x06\x07"),
            "the archive has a Zip64 end of central directory locator"
        );

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        assert_eq!(archive.entries.len(), COUNT as usize);
        for i in [0u32, 1, 32_767, COUNT - 1] {
            let name = format!("e/{i:05}.bin");
            assert_eq!(archive.read_entry(&name).unwrap(), vec![(i % 251) as u8]);
        }
    }

    #[test]
    fn zip_writer_forced_zip64_round_trips_through_the_reader() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("forced_zip64.zip");
        let entries: [(&str, &[u8]); 3] = [
            (MANIFEST_NAME, br#"{ "app": "flumen" }"#),
            ("images/one", b"tiny"),
            ("images/two", &[0xAB; 700]),
        ];
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new_force_zip64(file);
        zip.write_entry(entries[0].0, entries[0].1, ZipMethod::Stored)
            .unwrap();
        zip.write_entry(entries[1].0, entries[1].1, ZipMethod::Deflated)
            .unwrap();
        zip.write_entry(entries[2].0, entries[2].1, ZipMethod::Stored)
            .unwrap();
        zip.finish().unwrap();
        keep_for_interop(&path, "forced_zip64.zip");

        let bytes = fs::read(&path).unwrap();
        // The first local header asks for Zip64 and carries both sizes in the
        // extra field while the classic size slots are all ones.
        assert_eq!(
            u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            VERSION_NEEDED_ZIP64
        );
        assert_eq!(
            u32::from_le_bytes(bytes[18..22].try_into().unwrap()),
            u32::MAX
        );
        assert_eq!(
            u32::from_le_bytes(bytes[22..26].try_into().unwrap()),
            u32::MAX
        );
        let name_len = u16::from_le_bytes(bytes[26..28].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[28..30].try_into().unwrap()) as usize;
        assert_eq!(extra_len, 20, "a Zip64 local header extra holds both sizes");
        let extra = &bytes[30 + name_len..30 + name_len + extra_len];
        assert_eq!(
            u16::from_le_bytes(extra[0..2].try_into().unwrap()),
            ZIP64_EXTRA_ID
        );
        assert_eq!(u16::from_le_bytes(extra[2..4].try_into().unwrap()), 16);
        assert_eq!(
            u64::from_le_bytes(extra[4..12].try_into().unwrap()),
            entries[0].1.len() as u64,
            "the uncompressed size comes first"
        );
        assert_eq!(
            u64::from_le_bytes(extra[12..20].try_into().unwrap()),
            entries[0].1.len() as u64
        );
        // The classic end record is still last, saturated, behind the Zip64
        // record and locator.
        let eocd = &bytes[bytes.len() - 22..];
        assert_eq!(
            u16::from_le_bytes(eocd[8..10].try_into().unwrap()),
            u16::MAX
        );
        assert_eq!(
            u32::from_le_bytes(eocd[12..16].try_into().unwrap()),
            u32::MAX
        );
        assert_eq!(
            u32::from_le_bytes(eocd[16..20].try_into().unwrap()),
            u32::MAX
        );
        assert_eq!(
            u32::from_le_bytes(
                bytes[bytes.len() - 42..bytes.len() - 38]
                    .try_into()
                    .unwrap()
            ),
            ZIP64_END_OF_CENTRAL_DIR_LOCATOR_SIG
        );

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        assert_eq!(archive.entries.len(), entries.len());
        for &(name, data) in &entries {
            assert_eq!(archive.read_entry(name).unwrap(), data, "{name}");
        }
    }

    #[test]
    fn small_zips_stay_plain_without_zip64_records() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("plain.zip");
        let entries: [(&str, &[u8]); 2] = [("a.txt", b"alpha"), ("b.txt", b"beta")];
        write_custom_zip(&path, &entries);
        keep_for_interop(&path, "plain.zip");

        let bytes = fs::read(&path).unwrap();
        assert!(
            !bytes.windows(4).any(|w| w == b"PK\x06\x06"),
            "no Zip64 end of central directory record"
        );
        assert!(
            !bytes.windows(4).any(|w| w == b"PK\x06\x07"),
            "no Zip64 end of central directory locator"
        );
        assert_eq!(
            u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            VERSION_NEEDED
        );
        let eocd = &bytes[bytes.len() - 22..];
        assert_eq!(u16::from_le_bytes(eocd[10..12].try_into().unwrap()), 2);

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        assert_eq!(archive.entries.len(), 2);
        assert_eq!(archive.read_entry("a.txt").unwrap(), b"alpha");
        assert_eq!(archive.read_entry("b.txt").unwrap(), b"beta");
    }

    #[test]
    fn streaming_entry_round_trips_multi_megabyte_data_with_crc_and_sizes() {
        /// Returns its data in chunks smaller than the writer's buffer.
        struct Chunks<'a> {
            data: &'a [u8],
            at: usize,
        }

        impl Read for Chunks<'_> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let left = self.data.len() - self.at;
                let len = left.min(out.len()).min(7_919);
                out[..len].copy_from_slice(&self.data[self.at..self.at + len]);
                self.at += len;
                Ok(len)
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("streamed.zip");
        let data: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let mut source = Chunks { data: &data, at: 0 };
        zip.write_entry_from_reader(
            "big.bin",
            &mut source,
            ZipMethod::Deflated,
            Some(data.len() as u64),
        )
        .unwrap();
        zip.finish().unwrap();

        let bytes = fs::read(&path).unwrap();
        let record = central_record(&bytes, "big.bin");
        let crc = u32::from_le_bytes(bytes[record + 16..record + 20].try_into().unwrap());
        let compressed =
            u32::from_le_bytes(bytes[record + 20..record + 24].try_into().unwrap()) as u64;
        let uncompressed =
            u32::from_le_bytes(bytes[record + 24..record + 28].try_into().unwrap()) as u64;
        assert_eq!(crc, crc32fast::hash(&data));
        assert_eq!(uncompressed, data.len() as u64);
        assert!(compressed < uncompressed, "the stream really was deflated");
        // The local header holds the same values as the central record.
        assert_eq!(u32::from_le_bytes(bytes[14..18].try_into().unwrap()), crc);
        assert_eq!(
            u32::from_le_bytes(bytes[18..22].try_into().unwrap()) as u64,
            compressed
        );
        assert_eq!(
            u32::from_le_bytes(bytes[22..26].try_into().unwrap()) as u64,
            uncompressed
        );

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        let mut read_back = Vec::new();
        assert_eq!(
            archive.read_entry_to("big.bin", &mut read_back).unwrap(),
            data.len() as u64
        );
        assert_eq!(read_back, data);
    }

    #[test]
    fn read_backup_info_refuses_a_high_ratio_manifest_bomb_before_inflating_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("manifest_bomb.zip");
        // A real manifest is a few hundred bytes. This one is 64 MiB of zeros,
        // which deflates to about 64 KiB while declaring its true size.
        let bomb = vec![0u8; 64 << 20];
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.write_entry(MANIFEST_NAME, &bomb, ZipMethod::Deflated)
            .unwrap();
        zip.write_entry(DB_NAME, b"not a database", ZipMethod::Stored)
            .unwrap();
        zip.finish().unwrap();
        drop(bomb);
        let zip_len = fs::metadata(&path).unwrap().len();
        assert!(
            zip_len < 1 << 20,
            "the bomb is far smaller on disk ({zip_len} bytes) than in memory"
        );

        // The declared-size check refuses it from the header, before any
        // inflater runs: a corrupt payload cannot change that answer.
        let mut bytes = fs::read(&path).unwrap();
        let record = central_record(&bytes, MANIFEST_NAME);
        let compressed =
            u32::from_le_bytes(bytes[record + 20..record + 24].try_into().unwrap()) as usize;
        let offset =
            u32::from_le_bytes(bytes[record + 42..record + 46].try_into().unwrap()) as usize;
        let data_start = offset
            + 30
            + u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize
            + u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
        assert!(compressed > 0 && data_start + compressed <= bytes.len());
        bytes[data_start] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();

        let error = read_backup_info(&path).unwrap_err();
        assert!(
            matches!(&error, RestoreError::InvalidArchive { reason }
                if reason.contains("more than") && reason.contains("metadata entry")),
            "refused from the header, not by inflating: {error:?}"
        );
    }

    #[test]
    fn restore_streams_a_multi_megabyte_database_and_image_into_staging_unchanged() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("BigSource");
        let (writer, _snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        drop(writer);
        // Fill a plain BLOB table until the database is several megabytes, so
        // its entry has to go through the deflate reader in chunks.
        let db_path = src_dir.join("flumen.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE filler (data BLOB);
             INSERT INTO filler VALUES (zeroblob(6 * 1024 * 1024));
             PRAGMA journal_mode = DELETE;",
        )
        .unwrap();
        drop(conn);
        let db_bytes = fs::read(&db_path).unwrap();
        assert!(
            db_bytes.len() > 5 * 1024 * 1024,
            "the test database is multi-megabyte: {} bytes",
            db_bytes.len()
        );

        let image_bytes = sample_png(21, 320, 240);
        let hash = ImageHash::from_bytes(Sha256::digest(&image_bytes).into());
        let image_name = format!("{IMAGES_PREFIX}{}", hash.to_hex());
        let manifest = format!(
            "{{ \"app\": \"flumen\", \"format\": 1, \"schema\": {}, \"created_at\": 1000, \"spaces\": 0, \"images\": 1 }}",
            MIGRATIONS.len()
        );

        let zip_path = temp.path().join("big.zip");
        let file = File::create(&zip_path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.write_entry(MANIFEST_NAME, manifest.as_bytes(), ZipMethod::Stored)
            .unwrap();
        zip.write_entry(DB_NAME, &db_bytes, ZipMethod::Deflated)
            .unwrap();
        zip.write_entry(&image_name, &image_bytes, ZipMethod::Deflated)
            .unwrap();
        zip.finish().unwrap();

        let target = temp.path().join("Restored");
        let info = prepare_restore(&zip_path, &target).unwrap();
        assert_eq!(info.schema, MIGRATIONS.len() as u32);
        let staging_name = fs::read_to_string(target.join(RESTORE_PENDING)).unwrap();
        let staging_dir = temp.path().join(staging_name.trim());
        assert_eq!(
            fs::read(staging_dir.join(DB_NAME)).unwrap(),
            db_bytes,
            "the database streamed to its staging file byte for byte"
        );
        assert_eq!(
            fs::read(staging_dir.join("images").join(hash.to_hex())).unwrap(),
            image_bytes,
            "the image streamed to its staging file byte for byte"
        );
        cancel_restore(&target).unwrap();
    }

    #[test]
    fn restore_takes_a_focus_backup_with_focus_db_as_flumen_db() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("OldFocus");
        let (writer, _snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        drop(writer);
        let conn = Connection::open(src_dir.join("flumen.db")).unwrap();
        conn.execute_batch("PRAGMA journal_mode = DELETE;").unwrap();
        drop(conn);
        let db_bytes = fs::read(src_dir.join("flumen.db")).unwrap();
        // What Focus wrote before the rename: its own app name and focus.db.
        let manifest = format!(
            "{{ \"app\": \"focus\", \"format\": 1, \"schema\": {}, \"created_at\": 1000, \"spaces\": 0, \"images\": 0 }}",
            MIGRATIONS.len()
        );
        let zip_path = temp.path().join("Focus backup 2026-11-20.zip");
        let mut zip = ZipWriter::new(File::create(&zip_path).unwrap());
        zip.write_entry(MANIFEST_NAME, manifest.as_bytes(), ZipMethod::Stored)
            .unwrap();
        zip.write_entry(LEGACY_DB_NAME, &db_bytes, ZipMethod::Deflated)
            .unwrap();
        zip.finish().unwrap();

        let info = read_backup_info(&zip_path).unwrap();
        assert_eq!(info.schema, MIGRATIONS.len() as u32);
        let target = temp.path().join("Restored");
        prepare_restore(&zip_path, &target).unwrap();
        let staging_name = fs::read_to_string(target.join(RESTORE_PENDING)).unwrap();
        let staging_dir = temp.path().join(staging_name.trim());
        assert_eq!(
            fs::read(staging_dir.join(DB_NAME)).unwrap(),
            db_bytes,
            "the old focus.db is restored as flumen.db"
        );
        assert!(!staging_dir.join(LEGACY_DB_NAME).exists());
        cancel_restore(&target).unwrap();

        // An archive with both names is ambiguous and refused.
        let both = temp.path().join("both.zip");
        let mut zip = ZipWriter::new(File::create(&both).unwrap());
        zip.write_entry(MANIFEST_NAME, manifest.as_bytes(), ZipMethod::Stored)
            .unwrap();
        zip.write_entry(DB_NAME, &db_bytes, ZipMethod::Deflated)
            .unwrap();
        zip.write_entry(LEGACY_DB_NAME, &db_bytes, ZipMethod::Deflated)
            .unwrap();
        zip.finish().unwrap();
        assert!(matches!(
            prepare_restore(&both, &temp.path().join("Both")),
            Err(RestoreError::InvalidArchive { .. })
        ));
    }

    #[test]
    fn restore_refuses_an_oversized_entry_or_a_bad_crc_and_leaves_no_staging() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("LiveData");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("sentinel.txt"), b"keep me").unwrap();
        let manifest = format!(
            "{{ \"app\": \"flumen\", \"format\": 1, \"schema\": {}, \"created_at\": 1000, \"spaces\": 0, \"images\": 0 }}",
            MIGRATIONS.len()
        );

        let assert_no_staging = || {
            assert_eq!(fs::read(target.join("sentinel.txt")).unwrap(), b"keep me");
            assert!(!target.join(RESTORE_PENDING).exists());
            let siblings: Vec<_> = fs::read_dir(temp.path())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("LiveData.restore-"))
                .collect();
            assert!(
                siblings.is_empty(),
                "the failed extraction left no staging folder: {siblings:?}"
            );
        };

        // 1. The deflate stream produces more than the header declares.
        let write_zip = |path: &Path, db: &[u8]| {
            let file = File::create(path).unwrap();
            let mut zip = ZipWriter::new(file);
            zip.write_entry(MANIFEST_NAME, manifest.as_bytes(), ZipMethod::Stored)
                .unwrap();
            zip.write_entry(DB_NAME, db, ZipMethod::Deflated).unwrap();
            zip.finish().unwrap();
        };
        let oversize_zip = temp.path().join("oversize.zip");
        write_zip(&oversize_zip, &vec![b'a'; 4096]);
        let mut bytes = fs::read(&oversize_zip).unwrap();
        let record = central_record(&bytes, DB_NAME);
        bytes[record + 24..record + 28].copy_from_slice(&100u32.to_le_bytes());
        fs::write(&oversize_zip, &bytes).unwrap();

        let mut archive = ZipReader::open(File::open(&oversize_zip).unwrap()).unwrap();
        let mut sink = Vec::new();
        let error = archive.read_entry_to(DB_NAME, &mut sink).unwrap_err();
        assert!(error.to_string().contains("expands past"), "{error}");
        assert!(
            sink.len() <= 100,
            "nothing past the declared size was written: {}",
            sink.len()
        );

        let error = prepare_restore(&oversize_zip, &target).unwrap_err();
        assert!(
            matches!(&error, RestoreError::InvalidArchive { reason }
                if reason.contains("expands past")),
            "{error:?}"
        );
        assert_no_staging();

        // 2. The bytes inflate to the right size but their CRC32 is wrong.
        let bad_crc_zip = temp.path().join("bad_crc.zip");
        write_zip(&bad_crc_zip, &vec![b'b'; 4096]);
        let mut bytes = fs::read(&bad_crc_zip).unwrap();
        let record = central_record(&bytes, DB_NAME);
        let crc = u32::from_le_bytes(bytes[record + 16..record + 20].try_into().unwrap());
        bytes[record + 16..record + 20].copy_from_slice(&(crc ^ 1).to_le_bytes());
        fs::write(&bad_crc_zip, &bytes).unwrap();

        let mut archive = ZipReader::open(File::open(&bad_crc_zip).unwrap()).unwrap();
        let mut sink = Vec::new();
        let error = archive.read_entry_to(DB_NAME, &mut sink).unwrap_err();
        assert!(error.to_string().contains("crc32 mismatch"), "{error}");

        let error = prepare_restore(&bad_crc_zip, &target).unwrap_err();
        assert!(
            matches!(&error, RestoreError::InvalidArchive { reason }
                if reason.contains("crc32 mismatch")),
            "{error:?}"
        );
        assert_no_staging();
    }

    #[test]
    fn restore_refuses_an_entry_claiming_more_compressed_bytes_than_the_file_holds() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("huge_compressed.zip");
        write_custom_zip(
            &path,
            &[(MANIFEST_NAME, b"{}"), (DB_NAME, b"not a database")],
        );
        let mut bytes = fs::read(&path).unwrap();
        let record = central_record(&bytes, MANIFEST_NAME);
        bytes[record + 20..record + 24].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&path, &bytes).unwrap();

        let error = read_backup_info(&path).unwrap_err();
        assert!(
            matches!(error, RestoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn restore_streaming_refuses_a_tiny_deflate_stream_that_claims_gigabytes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("zip_bomb_claim.zip");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.write_entry(DB_NAME, b"tiny", ZipMethod::Deflated)
            .unwrap();
        zip.finish().unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let record = central_record(&bytes, DB_NAME);
        bytes[record + 24..record + 28].copy_from_slice(&0xFFFF_FFFE_u32.to_le_bytes());
        fs::write(&path, &bytes).unwrap();

        // The streaming path never allocates the declared size: it stops at
        // the stream's real end and reports the mismatch.
        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        let mut sink = Vec::new();
        let error = archive.read_entry_to(DB_NAME, &mut sink).unwrap_err();
        assert!(error.to_string().contains("size mismatch"), "{error}");
        assert_eq!(sink, b"tiny");
    }

    #[test]
    fn restore_refuses_a_zip64_offset_near_u64_max() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("huge_offset.zip");
        write_custom_zip_with(&path, &[(DB_NAME, b"tiny")], true);
        let mut bytes = fs::read(&path).unwrap();
        let record = first_central_record(&bytes);
        let name_len =
            u16::from_le_bytes(bytes[record + 28..record + 30].try_into().unwrap()) as usize;
        let extra = record + 46 + name_len;
        assert_eq!(
            u16::from_le_bytes(bytes[extra..extra + 2].try_into().unwrap()),
            ZIP64_EXTRA_ID
        );
        // The central Zip64 extra holds uncompressed, compressed, then offset.
        let offset_at = extra + 4 + 16;
        bytes[offset_at..offset_at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        fs::write(&path, &bytes).unwrap();

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        let error = archive.read_entry(DB_NAME).unwrap_err();
        assert!(
            matches!(error, RestoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn restore_refuses_deflate_output_longer_than_its_declared_size() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("longer_deflate.zip");
        let data = vec![b'a'; 4096];
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.write_entry(DB_NAME, &data, ZipMethod::Deflated)
            .unwrap();
        zip.finish().unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let record = central_record(&bytes, DB_NAME);
        bytes[record + 24..record + 28].copy_from_slice(&100_u32.to_le_bytes());
        fs::write(&path, &bytes).unwrap();

        let mut archive = ZipReader::open(File::open(&path).unwrap()).unwrap();
        let error = archive.read_entry(DB_NAME).unwrap_err();
        assert!(
            matches!(&error, RestoreError::InvalidArchive { reason } if reason.contains("expands past")),
            "{error:?}"
        );
    }

    #[test]
    fn restore_refuses_missing_manifest_newer_schema_bad_image_hash_dotdot_path_and_corrupt_db() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();
        let valid_src = temp.path().join("ValidSrc");
        let (writer, _) = start(valid_src.join("flumen.db")).wait().unwrap();
        drop(writer);
        let valid_db = fs::read(valid_src.join("flumen.db")).unwrap();
        let valid_manifest = format!(
            "{{ \"app\": \"flumen\", \"format\": 1, \"schema\": {}, \"created_at\": 1000, \"spaces\": 0, \"images\": 0 }}",
            MIGRATIONS.len()
        );

        let target_dir = temp.path().join("LiveData");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(target_dir.join("sentinel.txt"), b"keep me").unwrap();

        let assert_untouched = || {
            assert_eq!(
                fs::read(target_dir.join("sentinel.txt")).unwrap(),
                b"keep me"
            );
            assert!(!target_dir.join(RESTORE_PENDING).exists());
            let siblings: Vec<_> = fs::read_dir(temp.path())
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| {
                    name.starts_with("LiveData.restore-")
                        || name.starts_with("LiveData-before-restore-")
                })
                .collect();
            assert!(
                siblings.is_empty(),
                "no staging or backup folder left: {siblings:?}"
            );
        };

        // 1. Zip with no manifest.
        let no_manifest = temp.path().join("no_manifest.zip");
        write_custom_zip(&no_manifest, &[(DB_NAME, &valid_db)]);
        assert!(matches!(
            read_backup_info(&no_manifest),
            Err(RestoreError::InvalidManifest { .. })
        ));
        assert!(matches!(
            prepare_restore(&no_manifest, &target_dir),
            Err(RestoreError::InvalidManifest { .. })
        ));
        assert_untouched();

        // 2. Zip with a newer schema in manifest.json.
        let newer_manifest_zip = temp.path().join("newer_manifest.zip");
        let newer_manifest = r#"{ "app": "flumen", "format": 1, "schema": 99, "created_at": 1000, "spaces": 0, "images": 0 }"#;
        write_custom_zip(
            &newer_manifest_zip,
            &[
                (MANIFEST_NAME, newer_manifest.as_bytes()),
                (DB_NAME, &valid_db),
            ],
        );
        assert_eq!(
            read_backup_info(&newer_manifest_zip),
            Err(RestoreError::TooNew {
                found: 99,
                supported: MIGRATIONS.len() as u32,
            })
        );
        assert_eq!(
            prepare_restore(&newer_manifest_zip, &target_dir),
            Err(RestoreError::TooNew {
                found: 99,
                supported: MIGRATIONS.len() as u32,
            })
        );
        assert_untouched();

        // 3. Zip with a bad image hash (both invalid hex name and mismatched SHA-256 bytes).
        let bad_name_zip = temp.path().join("bad_image_name.zip");
        write_custom_zip(
            &bad_name_zip,
            &[
                (MANIFEST_NAME, valid_manifest.as_bytes()),
                (DB_NAME, &valid_db),
                ("images/not-a-valid-sha256", b"bytes"),
            ],
        );
        assert!(matches!(
            prepare_restore(&bad_name_zip, &target_dir),
            Err(RestoreError::BadImageHash { .. })
        ));
        assert_untouched();

        let bad_bytes_zip = temp.path().join("bad_image_bytes.zip");
        let fake_hash = format!("images/{}", "a".repeat(64));
        write_custom_zip(
            &bad_bytes_zip,
            &[
                (MANIFEST_NAME, valid_manifest.as_bytes()),
                (DB_NAME, &valid_db),
                (&fake_hash, b"definitely does not hash to all a"),
            ],
        );
        assert!(matches!(
            prepare_restore(&bad_bytes_zip, &target_dir),
            Err(RestoreError::BadImageHash { .. })
        ));
        assert_untouched();

        // 4. Zip with `..` or absolute paths.
        for unsafe_entry in [
            "../outside.txt",
            "images/../../outside.txt",
            "/etc/passwd",
            r"images\..\..\evil.dll",
            "C:evil.txt",
        ] {
            let traversal_zip = temp.path().join("traversal.zip");
            write_custom_zip(
                &traversal_zip,
                &[
                    (MANIFEST_NAME, valid_manifest.as_bytes()),
                    (DB_NAME, &valid_db),
                    (unsafe_entry, b"pwn"),
                ],
            );
            assert!(
                matches!(
                    read_backup_info(&traversal_zip),
                    Err(RestoreError::InvalidArchive { .. })
                ),
                "read_backup_info refused {unsafe_entry}"
            );
            assert!(
                matches!(
                    prepare_restore(&traversal_zip, &target_dir),
                    Err(RestoreError::InvalidArchive { .. })
                ),
                "prepare_restore refused {unsafe_entry}"
            );
            assert_untouched();
        }

        // 5. Zip with a corrupt database (not SQLite, damaged page failing integrity_check, and missing referenced image).
        let garbage_db_zip = temp.path().join("garbage_db.zip");
        write_custom_zip(
            &garbage_db_zip,
            &[
                (MANIFEST_NAME, valid_manifest.as_bytes()),
                (DB_NAME, b"not a sqlite database at all"),
            ],
        );
        assert!(matches!(
            prepare_restore(&garbage_db_zip, &target_dir),
            Err(RestoreError::CorruptDatabase { .. })
        ));
        assert_untouched();

        let mut damaged_db = valid_db.clone();
        // Corrupt the header of every b-tree page after page 1 so SQLite
        // opens the file but `PRAGMA integrity_check` or schema read fails,
        // wherever the tables happen to sit.
        let page = u16::from_be_bytes([damaged_db[16], damaged_db[17]]) as usize;
        let page = if page == 1 { 65_536 } else { page.max(512) };
        let len = damaged_db.len();
        for start in (page..len).step_by(page) {
            for byte in &mut damaged_db[start..(start + 64).min(len)] {
                *byte = 0xFF;
            }
        }
        let damaged_db_zip = temp.path().join("damaged_db.zip");
        write_custom_zip(
            &damaged_db_zip,
            &[
                (MANIFEST_NAME, valid_manifest.as_bytes()),
                (DB_NAME, &damaged_db),
            ],
        );
        assert!(matches!(
            prepare_restore(&damaged_db_zip, &target_dir),
            Err(RestoreError::CorruptDatabase { .. })
        ));
        assert_untouched();
    }

    #[test]
    fn startup_swap_recovers_or_rolls_back_after_a_kill_at_each_rename_step() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();

        // Build a valid backup zip with a recognizable Space title.
        let src_dir = temp.path().join("Source");
        let (writer, snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));
        let space = library.create_space(Layout::Pages, t(2_000));
        library.rename_space(space, "Restored Space", t(2_100));
        writer.flush(Duration::from_secs(2)).unwrap();
        let zip_path = temp.path().join("backup.zip");
        writer.backup(&src_dir, &zip_path, t(3_000)).unwrap();
        drop((library, writer));

        let make_old_data_dir = |name: &str| -> PathBuf {
            let dir = temp.path().join(name);
            let (w, s) = start(dir.join("flumen.db")).wait().unwrap();
            let mut lib = Library::open(s, w.clone(), t(500));
            let old = lib.create_space(Layout::Pages, t(600));
            lib.rename_space(old, "Old Space", t(700));
            w.flush(Duration::from_secs(2)).unwrap();
            drop((lib, w));
            dir
        };

        let space_titles = |dir: &Path| -> Vec<String> {
            let (w, s) = start(dir.join("flumen.db")).wait().unwrap();
            drop(w);
            s.spaces
                .into_iter()
                .filter(|sp| !sp.is_inbox())
                .filter_map(|sp| sp.title().map(|t| t.as_str().to_owned()))
                .collect()
        };

        // 1. Kill before step 1 (normal startup after `prepare_restore`).
        let dir1 = make_old_data_dir("Case1");
        prepare_restore(&zip_path, &dir1).unwrap();
        let before1 = finish_pending_restore(&dir1).unwrap().unwrap();
        assert_eq!(space_titles(&dir1), vec!["Restored Space".to_owned()]);
        assert_eq!(space_titles(&before1), vec!["Old Space".to_owned()]);
        assert!(!before1.join(RESTORE_PENDING).exists());

        // 2. Kill right after step 1 (`data_dir` renamed to `<name>-before-restore-<stamp>`,
        //    which still holds `restore-pending`, before `<name>.restore-<stamp>` is renamed to `data_dir`).
        let dir2 = make_old_data_dir("Case2");
        prepare_restore(&zip_path, &dir2).unwrap();
        let marker_text = fs::read_to_string(dir2.join(RESTORE_PENDING)).unwrap();
        let staging_name = marker_text.trim();
        let stamp = staging_name.strip_prefix("Case2.restore-").unwrap();
        let backup2 = temp.path().join(format!("Case2-before-restore-{stamp}"));
        // Simulate step 1 completed, then killed before step 2:
        fs::rename(&dir2, &backup2).unwrap();
        assert!(!dir2.exists());
        assert!(has_pending_restore(&dir2));

        let finished2 = finish_pending_restore(&dir2).unwrap().unwrap();
        assert_eq!(finished2, backup2);
        assert_eq!(space_titles(&dir2), vec!["Restored Space".to_owned()]);
        assert_eq!(space_titles(&backup2), vec!["Old Space".to_owned()]);
        assert!(!backup2.join(RESTORE_PENDING).exists());

        // 3. Kill right after step 2 (`staging` renamed to `data_dir`, before
        //    `restore-pending` is removed from `<name>-before-restore-<stamp>`).
        let dir3 = make_old_data_dir("Case3");
        prepare_restore(&zip_path, &dir3).unwrap();
        let marker_text = fs::read_to_string(dir3.join(RESTORE_PENDING)).unwrap();
        let staging_name = marker_text.trim();
        let stamp = staging_name.strip_prefix("Case3.restore-").unwrap();
        let backup3 = temp.path().join(format!("Case3-before-restore-{stamp}"));
        let staging3 = temp.path().join(staging_name);
        fs::rename(&dir3, &backup3).unwrap();
        fs::rename(&staging3, &dir3).unwrap();
        assert!(backup3.join(RESTORE_PENDING).exists());
        assert!(
            !has_pending_restore(&dir3),
            "a finished restore with a leftover marker in its kept-aside folder is not pending"
        );

        assert_eq!(finish_pending_restore(&dir3).unwrap(), None);
        assert!(!backup3.join(RESTORE_PENDING).exists());
        assert!(!has_pending_restore(&dir3));
        assert_eq!(space_titles(&dir3), vec!["Restored Space".to_owned()]);
        assert_eq!(space_titles(&backup3), vec!["Old Space".to_owned()]);

        // 4. Kill after step 1 when the staging folder was lost/incomplete -> rolls back to Old Space.
        let dir4 = make_old_data_dir("Case4");
        prepare_restore(&zip_path, &dir4).unwrap();
        let marker_text = fs::read_to_string(dir4.join(RESTORE_PENDING)).unwrap();
        let staging_name = marker_text.trim();
        let stamp = staging_name.strip_prefix("Case4.restore-").unwrap();
        let backup4 = temp.path().join(format!("Case4-before-restore-{stamp}"));
        let staging4 = temp.path().join(staging_name);
        fs::rename(&dir4, &backup4).unwrap();
        fs::remove_dir_all(&staging4).unwrap();

        assert_eq!(finish_pending_restore(&dir4).unwrap(), None);
        assert!(dir4.exists(), "rolled back to original data folder");
        assert!(!dir4.join(RESTORE_PENDING).exists());
        assert_eq!(space_titles(&dir4), vec!["Old Space".to_owned()]);
    }

    fn journal_path(db_path: &Path) -> PathBuf {
        let mut path = db_path.as_os_str().to_owned();
        path.push("-journal");
        PathBuf::from(path)
    }

    /// Writes the hot journal SQLite leaves when a process is killed between
    /// journaling page 1 and writing it, which is the state a kill inside the
    /// first open's DELETE-to-WAL switch leaves: the journal holds page 1's
    /// pre-image and its header's database size, and the file still says
    /// rollback mode. The record's bytes and checksum follow the format
    /// `pager_cksum` reads, so SQLite rolls it back for real.
    fn write_hot_page_one_journal(db_path: &Path) {
        let db = fs::read(db_path).unwrap();
        let raw_page_size = u16::from_be_bytes([db[16], db[17]]);
        let page_size = if raw_page_size == 1 {
            65536
        } else {
            raw_page_size as usize
        };
        assert!(page_size >= 512);
        let pages = u32::from_be_bytes(db[28..32].try_into().unwrap());
        let page_one = &db[..page_size];

        const SECTOR: usize = 512;
        const NONCE: u32 = 0x51ce_5eed;
        let mut journal = Vec::new();
        journal.extend_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
        journal.extend_from_slice(&1u32.to_be_bytes()); // one page record
        journal.extend_from_slice(&NONCE.to_be_bytes()); // checksum seed
        journal.extend_from_slice(&pages.to_be_bytes()); // size before the transaction
        journal.extend_from_slice(&(SECTOR as u32).to_be_bytes());
        journal.extend_from_slice(&(page_size as u32).to_be_bytes());
        journal.resize(SECTOR, 0);
        journal.extend_from_slice(&1u32.to_be_bytes()); // page 1
        journal.extend_from_slice(page_one);
        // pager_cksum: the seed plus every 200th byte counting down from
        // page_size - 200.
        let mut cksum = NONCE;
        let mut i = page_size as isize - 200;
        while i > 0 {
            cksum = cksum.wrapping_add(page_one[i as usize] as u32);
            i -= 200;
        }
        journal.extend_from_slice(&cksum.to_be_bytes());
        fs::write(journal_path(db_path), journal).unwrap();
    }

    #[test]
    fn a_restore_killed_inside_the_first_wal_switch_recovers_on_the_next_open() {
        let _exclusive = exclusive();
        let temp = tempfile::tempdir().unwrap();

        let src_dir = temp.path().join("Source");
        let (writer, snapshot) = start(src_dir.join("flumen.db")).wait().unwrap();
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));
        let space = library.create_space(Layout::Pages, t(2_000));
        library.rename_space(space, "Restored Space", t(2_100));
        writer.flush(Duration::from_secs(2)).unwrap();
        let zip_path = temp.path().join("backup.zip");
        writer.backup(&src_dir, &zip_path, t(3_000)).unwrap();
        drop((library, writer));

        let live = temp.path().join("Live");
        prepare_restore(&zip_path, &live).unwrap();
        finish_pending_restore(&live).unwrap();
        let db_path = live.join("flumen.db");
        let expected = dump_all_tables(&db_path);

        // The backup is written in rollback mode, so the first open switches
        // it to WAL. A kill in that transaction leaves page 1 journaled and
        // the header still saying rollback, which a read-only check cannot
        // roll back.
        let header = fs::read(&db_path).unwrap();
        assert_eq!(
            (header[18], header[19]),
            (1, 1),
            "the restored file is in rollback mode"
        );
        write_hot_page_one_journal(&db_path);

        let error = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap_err();
        match error {
            rusqlite::Error::SqliteFailure(error, _) => {
                assert_eq!(error.code, rusqlite::ErrorCode::ReadOnly);
                assert_eq!(
                    error.extended_code, 776,
                    "SQLITE_READONLY_ROLLBACK: only a read-write open can roll back"
                );
            }
            other => panic!("the read-only check was expected to need a rollback: {other:?}"),
        }

        // The app's own open rolls the journal back and finishes the switch;
        // the restored backup's data is intact and no journal is left.
        let (conn, snapshot) = crate::open::open_and_load(&db_path).unwrap();
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        assert!(
            !journal_path(&db_path).exists(),
            "the hot journal was rolled back"
        );
        assert_eq!(snapshot.spaces.iter().filter(|s| !s.is_inbox()).count(), 1);
        let titles: Vec<&str> = snapshot
            .spaces
            .iter()
            .filter(|s| !s.is_inbox())
            .filter_map(|s| s.title().map(|title| title.as_str()))
            .collect();
        assert_eq!(titles, ["Restored Space"]);
        drop(conn);
        assert_eq!(
            dump_all_tables(&db_path),
            expected,
            "the recovery kept every row of the backup"
        );
    }

    #[test]
    fn orphan_cleanup_removes_unused_hash_files_and_keeps_trashed_space_images_and_non_hash_files()
    {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("Flumen");
        let images_dir = data_dir.join("images");
        let store = ImageStore::new(images_dir.clone());

        let (img_active, _) = put_image(&store, 1, 20, 20);
        let (img_trashed, _) = put_image(&store, 2, 24, 24);
        let (img_inbox, _) = put_image(&store, 3, 28, 28);
        let (img_orphan1, bytes_orphan1) = put_image(&store, 4, 32, 32);
        let (img_orphan2, bytes_orphan2) = put_image(&store, 5, 36, 36);

        // Non-hash files in `images/` that must be left alone.
        let part_file = images_dir.join(format!("{}.99-0.part", "ab".repeat(32)));
        let notes_file = images_dir.join("notes.txt");
        let upper_hex = images_dir.join("CD".repeat(32));
        fs::write(&part_file, b"partial").unwrap();
        fs::write(&notes_file, b"keep notes").unwrap();
        fs::write(&upper_hex, b"uppercase").unwrap();

        let (writer, snapshot) = start(data_dir.join("flumen.db")).wait().unwrap();
        let t = Timestamp::from_millis;
        let mut library = Library::open(snapshot, writer.clone(), t(1_000));
        let active = library.create_space(Layout::Pages, t(2_000));
        let trashed = library.create_space(Layout::Pages, t(3_000));

        let mut sink = writer.clone();
        let make_img_block = |last: u8, space, image| {
            let mut id = [0u8; 16];
            id[0] = 0x77;
            id[15] = last;
            Block::from_stored(
                BlockId::from_bytes(&id).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![0x90]).unwrap(),
                BlockKind::Image {
                    image,
                    fit: ImageFit::Own(ImageWidth::from_stored(120).unwrap()),
                },
                String::new(),
                Marks::from_spans("", &[]).unwrap(),
                Some(t(3_500)),
            )
            .unwrap()
        };
        sink.persist(vec![
            Change::Block(make_img_block(1, active, img_active)),
            Change::Block(make_img_block(2, trashed, img_trashed)),
            Change::Block(make_img_block(3, SpaceId::INBOX, img_inbox)),
        ]);
        library.trash_space(trashed, t(4_000));
        writer.flush(Duration::from_secs(2)).unwrap();

        let expected_removed_bytes = (bytes_orphan1.len() + bytes_orphan2.len()) as u64;
        let (removed_count, removed_bytes) = writer.remove_unused_images(&data_dir);
        assert_eq!(removed_count, 2);
        assert_eq!(removed_bytes, expected_removed_bytes);

        // Second call removes nothing.
        assert_eq!(writer.remove_unused_images(&data_dir), (0, 0));

        // Used images (including trashed Space and Inbox) are kept.
        assert!(images_dir.join(img_active.hash.to_hex()).is_file());
        assert!(images_dir.join(img_trashed.hash.to_hex()).is_file());
        assert!(images_dir.join(img_inbox.hash.to_hex()).is_file());

        // Unused `<64 lowercase hex>` images are gone.
        assert!(!images_dir.join(img_orphan1.hash.to_hex()).exists());
        assert!(!images_dir.join(img_orphan2.hash.to_hex()).exists());

        // Non-hash files are untouched.
        assert_eq!(fs::read(&part_file).unwrap(), b"partial");
        assert_eq!(fs::read(&notes_file).unwrap(), b"keep notes");
        assert_eq!(fs::read(&upper_hex).unwrap(), b"uppercase");

        // Also verify cleanup after a restart, with a fresh Writer.
        drop((library, sink, writer));
        let (img_orphan3, bytes_orphan3) = put_image(&store, 6, 40, 40);
        assert!(images_dir.join(img_orphan3.hash.to_hex()).is_file());
        let (restarted, _) = start(data_dir.join("flumen.db")).wait().unwrap();
        assert_eq!(
            restarted.remove_unused_images(&data_dir),
            (1, bytes_orphan3.len() as u64)
        );
        drop(restarted);
        assert!(!images_dir.join(img_orphan3.hash.to_hex()).exists());
        assert!(images_dir.join(img_trashed.hash.to_hex()).is_file());
    }
}
