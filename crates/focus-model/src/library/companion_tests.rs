use super::*;
use crate::companion::{Hotkey, IconOffset};

#[derive(Default)]
struct Sink(Vec<Sent>);

#[derive(PartialEq, Debug)]
enum Sent {
    Batch(Vec<Change>),
    CommitNow,
}

impl Persist for Sink {
    fn persist(&mut self, changes: Vec<Change>) {
        self.0.push(Sent::Batch(changes));
    }

    fn commit_now(&mut self) {
        self.0.push(Sent::CommitNow);
    }
}

type Lib = Library<Sink>;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn monitor(name: &str) -> MonitorKey {
    MonitorKey::new(name).unwrap()
}

fn offset(x: i64, y: i64) -> IconOffset {
    IconOffset::new(x, y).unwrap()
}

fn place(name: &str, x: i64, y: i64, at: i64) -> IconPlace {
    IconPlace::from_stored(monitor(name), offset(x, y), t(at))
}

fn lib(snapshot: Snapshot) -> Lib {
    Library::open(snapshot, Sink::default(), t(0))
}

fn sent(lib: &mut Lib) -> Vec<Sent> {
    std::mem::take(&mut lib.sink.0)
}

fn places(lib: &Lib) -> Vec<IconPlace> {
    lib.icon_places().cloned().collect()
}

#[test]
fn a_new_file_has_the_default_companion_and_no_places() {
    let lib = lib(Snapshot::default());
    assert_eq!(lib.companion(), Companion::DEFAULT);
    assert_eq!(places(&lib), vec![]);
}

#[test]
fn the_stored_record_and_places_load_with_places_in_monitor_order() {
    let off = Companion::from_stored(false, false, "Ctrl+Shift+K").unwrap();
    let mut lib = lib(Snapshot {
        companion: off,
        icon_places: vec![
            place(r"\\.\DISPLAY2", 10, 20, 500),
            place(r"\\.\DISPLAY1", 30, 40, 900),
        ],
        ..Snapshot::default()
    });

    assert_eq!(lib.companion(), off);
    assert_eq!(
        places(&lib),
        vec![
            place(r"\\.\DISPLAY1", 30, 40, 900),
            place(r"\\.\DISPLAY2", 10, 20, 500)
        ]
    );
    assert_eq!(sent(&mut lib), vec![], "opening writes nothing");
}

#[test]
fn set_companion_writes_one_batch_and_nothing_when_unchanged() {
    let mut lib = lib(Snapshot::default());
    let hidden = Companion::DEFAULT.with_icon_shown(false);
    let alt_f9 = hidden.with_hotkey(Hotkey::parse("Alt+F9").unwrap());

    lib.set_companion(Companion::DEFAULT);
    assert_eq!(sent(&mut lib), vec![], "the default again");

    lib.set_companion(hidden);
    lib.set_companion(hidden);
    lib.set_companion(alt_f9);

    assert_eq!(lib.companion(), alt_f9);
    assert_eq!(
        sent(&mut lib),
        vec![
            Sent::Batch(vec![Change::Companion(hidden)]),
            Sent::Batch(vec![Change::Companion(alt_f9)]),
        ],
        "one batch per change, none for a repeat, and no commit at once"
    );
}

#[test]
fn placing_the_icon_writes_once_and_makes_that_monitor_the_latest() {
    let mut lib = lib(Snapshot::default());
    let (one, two) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2");

    lib.place_icon(monitor(one), offset(100, 200), t(1000));
    lib.place_icon(monitor(two), offset(5, 6), t(2000));
    assert_eq!(
        sent(&mut lib),
        vec![
            Sent::Batch(vec![Change::IconPlace(place(one, 100, 200, 1000))]),
            Sent::Batch(vec![Change::IconPlace(place(two, 5, 6, 2000))]),
        ]
    );

    lib.place_icon(monitor(two), offset(5, 6), t(3000));
    assert_eq!(
        sent(&mut lib),
        vec![],
        "the latest place again writes nothing"
    );

    lib.place_icon(monitor(one), offset(100, 200), t(4000));
    assert_eq!(
        sent(&mut lib),
        vec![Sent::Batch(vec![Change::IconPlace(place(
            one, 100, 200, 4000
        ))])],
        "the same offset on a monitor that isn't the latest makes it the latest"
    );

    lib.place_icon(monitor(one), offset(101, 200), t(5000));
    assert_eq!(
        sent(&mut lib),
        vec![Sent::Batch(vec![Change::IconPlace(place(
            one, 101, 200, 5000
        ))])],
        "a new offset on the latest monitor"
    );
    assert_eq!(
        places(&lib),
        vec![place(one, 101, 200, 5000), place(two, 5, 6, 2000)]
    );
}

#[test]
fn a_place_made_after_the_clock_went_back_is_still_the_latest() {
    let mut lib = lib(Snapshot {
        icon_places: vec![place("a", 1, 1, 9000)],
        ..Snapshot::default()
    });

    lib.place_icon(monitor("b"), offset(2, 2), t(4000));

    assert_eq!(
        sent(&mut lib),
        vec![Sent::Batch(vec![Change::IconPlace(place("b", 2, 2, 9001))])]
    );
}
