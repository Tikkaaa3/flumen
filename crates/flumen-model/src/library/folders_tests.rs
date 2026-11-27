use super::*;
use crate::Refused;

type Lib = Library<Vec<Vec<Change>>>;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open() -> Lib {
    let mut lib = Library::open(
        Snapshot {
            ui: UiState::new(Page::Spaces, None),
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    lib.sink.clear();
    lib
}

fn note(lib: &mut Lib) -> SpaceId {
    lib.create_space(Layout::Pages, t(1))
}

#[test]
fn a_folder_holds_notes_and_folders_and_names_its_path() {
    let mut lib = open();
    let projects = lib.create_folder("Projects", None, t(2)).unwrap();
    let flumen = lib
        .create_folder("  Flumen  ", Some(projects), t(3))
        .unwrap();
    let a = note(&mut lib);
    lib.set_space_folder(a, Some(flumen)).unwrap();
    assert_eq!(lib.space_folder(a), Some(flumen));
    assert_eq!(lib.folder_path(flumen), "Projects/Flumen");
    assert_eq!(lib.child_folders(None).len(), 1);
    assert_eq!(lib.child_folders(Some(projects))[0].name(), "Flumen");
    let saved = lib.sink.concat();
    assert!(
        saved
            .iter()
            .any(|c| matches!(c, Change::Folder(f) if f.id() == flumen))
    );
    assert!(
        saved
            .iter()
            .any(|c| matches!(c, Change::Space(s) if s.folder() == Some(flumen)))
    );
}

#[test]
fn names_beside_each_other_differ_and_empty_ones_are_refused() {
    let mut lib = open();
    let a = lib.create_folder("Ideas", None, t(2)).unwrap();
    assert_eq!(lib.create_folder("ideas", None, t(2)), Err(Refused));
    assert_eq!(lib.create_folder("   ", None, t(2)), Err(Refused));
    assert_eq!(lib.free_folder_name(None, "Ideas"), "Ideas 2");
    let b = lib.create_folder("Ideas", Some(a), t(2)).unwrap();
    assert_eq!(lib.rename_folder(b, "IDEAS", t(3)), Ok(()));
    assert_eq!(lib.create_folder("a/b", None, t(2)).map(|_| ()), Ok(()));
    assert!(lib.folders().any(|f| f.name() == "a-b"));
}

#[test]
fn a_folder_never_moves_into_itself() {
    let mut lib = open();
    let a = lib.create_folder("A", None, t(2)).unwrap();
    let b = lib.create_folder("B", Some(a), t(2)).unwrap();
    assert_eq!(lib.move_folder(a, Some(b), t(3)), Err(Refused));
    assert_eq!(lib.move_folder(a, Some(a), t(3)), Err(Refused));
    assert_eq!(lib.move_folder(b, None, t(3)), Ok(()));
    assert_eq!(lib.folder(b).unwrap().parent(), None);
}

#[test]
fn deleting_a_folder_moves_what_it_holds_up_and_deletes_no_note() {
    let mut lib = open();
    let top = lib.create_folder("Top", None, t(2)).unwrap();
    let gone = lib.create_folder("Gone", Some(top), t(2)).unwrap();
    let inner = lib.create_folder("Inner", Some(gone), t(2)).unwrap();
    // A folder of the same name already waits where Inner moves to.
    lib.create_folder("Inner", Some(top), t(2)).unwrap();
    let a = note(&mut lib);
    lib.set_space_folder(a, Some(gone)).unwrap();
    lib.delete_folder(gone, t(5)).unwrap();
    assert!(lib.folder(gone).is_none());
    assert_eq!(lib.space_folder(a), Some(top));
    assert!(lib.space(a).unwrap().is_active());
    let inner = lib.folder(inner).unwrap();
    assert_eq!(inner.parent(), Some(top));
    assert_eq!(inner.name(), "Inner 2");
}

#[test]
fn a_path_finds_or_makes_each_folder() {
    let mut lib = open();
    let made = lib
        .ensure_folder_path("Projects/Flumen", t(2))
        .unwrap()
        .unwrap();
    let again = lib.ensure_folder_path(" projects / FLUMEN ", t(3)).unwrap();
    assert_eq!(again, Some(made));
    assert_eq!(lib.folders().count(), 2);
    assert_eq!(lib.ensure_folder_path("", t(3)), Ok(None));
}

#[test]
fn a_gone_folder_or_the_inbox_takes_no_note() {
    let mut lib = open();
    let a = lib.create_folder("A", None, t(2)).unwrap();
    assert_eq!(lib.set_space_folder(SpaceId::INBOX, Some(a)), Err(Refused));
    let n = note(&mut lib);
    lib.delete_folder(a, t(3)).unwrap();
    assert_eq!(lib.set_space_folder(n, Some(a)), Err(Refused));
}
