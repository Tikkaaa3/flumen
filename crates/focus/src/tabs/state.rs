//! The open tabs, the active one, and the note to the side, with no GPUI.
//! A note is open in one place at most: one tab, or the side pane. Every
//! verb keeps that, and `restore` repairs a saved state that breaks it.

use focus_model::SpaceId;
use serde_json::{Value, json};

/// The side pane's width when nothing set it, and its limits.
pub const SIDE_WIDTH: f32 = 420.;
pub const SIDE_MIN: f32 = 260.;
/// How many closed notes `Ctrl+Shift+T` can bring back.
const CLOSED_KEPT: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Note(SpaceId),
    /// The new tab page, with Open, New note space, and New note page.
    New,
}

impl Tab {
    pub fn note(self) -> Option<SpaceId> {
        match self {
            Tab::Note(id) => Some(id),
            Tab::New => None,
        }
    }
}

/// The note to the side, and where its tab was, so closing the pane gives
/// the tab back in its place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Side {
    pub note: SpaceId,
    pub from: usize,
}

/// Where a note is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Tab(usize),
    Side,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Tabs {
    /// Never empty: closing the last tab leaves the new tab page.
    tabs: Vec<Tab>,
    active: usize,
    side: Option<Side>,
    side_width: f32,
    /// The notes closed this session, the last closed last.
    closed: Vec<SpaceId>,
}

impl Default for Tabs {
    fn default() -> Self {
        Tabs {
            tabs: vec![Tab::New],
            active: 0,
            side: None,
            side_width: SIDE_WIDTH,
            closed: Vec::new(),
        }
    }
}

impl Tabs {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> Tab {
        self.tabs[self.active]
    }

    pub fn side(&self) -> Option<SpaceId> {
        self.side.map(|side| side.note)
    }

    pub fn side_width(&self) -> f32 {
        self.side_width
    }

    pub fn set_side_width(&mut self, width: f32) {
        if width.is_finite() {
            self.side_width = width.max(SIDE_MIN);
        }
    }

    /// Every note open in a tab or to the side.
    pub fn notes(&self) -> impl Iterator<Item = SpaceId> + '_ {
        self.tabs
            .iter()
            .filter_map(|tab| tab.note())
            .chain(self.side())
    }

    pub fn place(&self, note: SpaceId) -> Option<Place> {
        if self.side() == Some(note) {
            return Some(Place::Side);
        }
        self.tabs
            .iter()
            .position(|tab| *tab == Tab::Note(note))
            .map(Place::Tab)
    }

    /// Shows `note`: its own tab when it has one, else a new tab after the
    /// active one, or the active tab when that is the new tab page. A note
    /// to the side stays there.
    pub fn open(&mut self, note: SpaceId) -> Place {
        if let Some(place) = self.place(note) {
            if let Place::Tab(ix) = place {
                self.active = ix;
            }
            return place;
        }
        self.closed.retain(|closed| *closed != note);
        if self.active() == Tab::New {
            self.tabs[self.active] = Tab::Note(note);
        } else {
            self.insert(self.active + 1, Tab::Note(note));
            self.active += 1;
        }
        Place::Tab(self.active)
    }

    /// Shows the new tab page: the one already open, or a new one after
    /// the active tab.
    pub fn new_tab(&mut self) {
        match self.tabs.iter().position(|tab| *tab == Tab::New) {
            Some(ix) => self.active = ix,
            None => {
                self.insert(self.active + 1, Tab::New);
                self.active += 1;
            }
        }
    }

    pub fn activate(&mut self, ix: usize) {
        if ix < self.tabs.len() {
            self.active = ix;
        }
    }

    /// The next tab, or with `back` the one before, round the ends.
    pub fn cycle(&mut self, back: bool) {
        let len = self.tabs.len();
        self.active = match back {
            true => (self.active + len - 1) % len,
            false => (self.active + 1) % len,
        };
    }

    /// Closes tab `ix`. Closing the active tab shows the one to its right,
    /// or to its left when it was the last, and closing the last tab of
    /// all leaves the new tab page.
    pub fn close(&mut self, ix: usize) {
        if ix >= self.tabs.len() {
            return;
        }
        if let Tab::Note(note) = self.remove(ix) {
            self.closed.retain(|closed| *closed != note);
            self.closed.push(note);
            if self.closed.len() > CLOSED_KEPT {
                self.closed.remove(0);
            }
        }
    }

    /// Opens the last closed note that `live` still allows and that isn't
    /// open again already, as `open` does.
    pub fn reopen(&mut self, live: impl Fn(SpaceId) -> bool) -> Option<SpaceId> {
        while let Some(note) = self.closed.pop() {
            if live(note) && self.place(note).is_none() {
                self.open(note);
                return Some(note);
            }
        }
        None
    }

    /// Moves tab `from` to `to`, keeping the same tab active.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let active = self.tabs[self.active];
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self
            .tabs
            .iter()
            .position(|t| *t == active)
            .unwrap_or_default();
    }

    /// Opens `note` to the side. Its tab, if it has one, leaves the strip,
    /// and a note already to the side gets its tab back first.
    pub fn open_to_side(&mut self, note: SpaceId) {
        if self.side() == Some(note) {
            return;
        }
        self.close_side();
        let from = match self.place(note) {
            Some(Place::Tab(ix)) => {
                self.remove(ix);
                ix
            }
            _ => self.active + 1,
        };
        self.closed.retain(|closed| *closed != note);
        self.side = Some(Side { note, from });
    }

    /// The split button: with no side pane, the active tab's note goes to
    /// the side and the main area shows its neighbour, or the new tab page.
    /// With one, it closes it.
    pub fn split(&mut self) {
        if self.side.is_some() {
            self.close_side();
        } else if let Tab::Note(note) = self.active() {
            self.open_to_side(note);
        }
    }

    /// Closes the side pane and gives its note its tab back where it was.
    /// A lone new tab page gives way to it.
    pub fn close_side(&mut self) {
        let Some(side) = self.side.take() else {
            return;
        };
        if self.tabs == [Tab::New] {
            self.tabs[0] = Tab::Note(side.note);
            return;
        }
        self.insert(side.from.min(self.tabs.len()), Tab::Note(side.note));
    }

    /// Trades the side note for the active tab's. With the new tab page
    /// active, the side note takes its place and the side pane closes.
    pub fn swap(&mut self) {
        let Some(side) = self.side else {
            return;
        };
        let main = self.active();
        self.tabs[self.active] = Tab::Note(side.note);
        self.side = main.note().map(|note| Side {
            note,
            from: self.active,
        });
    }

    /// Drops every note `live` refuses, as a note moved to the Trash
    /// leaves its tab, the side pane, and the reopen list. Returns whether
    /// anything left.
    pub fn retain(&mut self, live: impl Fn(SpaceId) -> bool) -> bool {
        let mut changed = false;
        if self.side.is_some_and(|side| !live(side.note)) {
            self.side = None;
            changed = true;
        }
        let mut ix = 0;
        while ix < self.tabs.len() {
            match self.tabs[ix] {
                Tab::Note(note) if !live(note) => {
                    self.remove(ix);
                    changed = true;
                }
                _ => ix += 1,
            }
        }
        self.closed.retain(|note| live(*note));
        changed
    }

    /// Takes tab `ix` out, keeping the active tab where the rules say and
    /// the side pane's way back in step.
    fn remove(&mut self, ix: usize) -> Tab {
        let tab = self.tabs.remove(ix);
        if let Some(side) = &mut self.side
            && side.from > ix
        {
            side.from -= 1;
        }
        if self.tabs.is_empty() {
            self.tabs.push(Tab::New);
            self.active = 0;
        } else if ix < self.active || (ix == self.active && ix == self.tabs.len()) {
            self.active -= 1;
        }
        tab
    }

    fn insert(&mut self, ix: usize, tab: Tab) {
        let ix = ix.min(self.tabs.len());
        self.tabs.insert(ix, tab);
        if ix <= self.active {
            self.active += 1;
        }
        if let Some(side) = &mut self.side
            && side.from >= ix
        {
            side.from += 1;
        }
    }

    /// What the tabs file holds. The reopen list stays with the session.
    pub fn to_json(&self) -> Value {
        json!({
            "tabs": self.tabs.iter().map(|tab| match tab {
                Tab::Note(id) => hex(*id),
                Tab::New => "new".to_owned(),
            }).collect::<Vec<_>>(),
            "active": self.active,
            "side": self.side.map(|side| hex(side.note)),
            "side_from": self.side.map_or(0, |side| side.from),
            "side_width": self.side_width,
        })
    }

    /// Reads what `to_json` wrote, keeping only the notes `live` allows,
    /// each in one place. Anything it can't read gives the default.
    pub fn from_json(value: &Value, live: impl Fn(SpaceId) -> bool) -> Tabs {
        let mut tabs = Tabs::default();
        let Some(list) = value.get("tabs").and_then(Value::as_array) else {
            return tabs;
        };
        let active = value.get("active").and_then(Value::as_u64).unwrap_or(0) as usize;
        let side = value
            .get("side")
            .and_then(Value::as_str)
            .and_then(parse_hex)
            .filter(|note| live(*note));
        let mut kept: Vec<Tab> = Vec::new();
        let mut active_kept = 0;
        for (ix, tab) in list.iter().enumerate() {
            let tab = match tab.as_str() {
                Some("new") => Tab::New,
                Some(text) => match parse_hex(text) {
                    Some(note) => Tab::Note(note),
                    None => continue,
                },
                None => continue,
            };
            let dropped = match tab {
                Tab::Note(note) => !live(note) || side == Some(note),
                Tab::New => false,
            };
            if dropped || kept.contains(&tab) {
                continue;
            }
            if ix <= active {
                active_kept = kept.len();
            }
            kept.push(tab);
        }
        if !kept.is_empty() {
            tabs.tabs = kept;
            tabs.active = active_kept.min(tabs.tabs.len() - 1);
        }
        if let Some(width) = value.get("side_width").and_then(Value::as_f64) {
            tabs.set_side_width(width as f32);
        }
        if let Some(note) = side {
            let from = value.get("side_from").and_then(Value::as_u64).unwrap_or(0) as usize;
            tabs.side = Some(Side {
                note,
                from: from.min(tabs.tabs.len()),
            });
        }
        tabs
    }
}

fn hex(id: SpaceId) -> String {
    id.to_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_hex(text: &str) -> Option<SpaceId> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..16)
        .map(|k| u8::from_str_radix(&text[2 * k..2 * k + 2], 16).ok())
        .collect();
    SpaceId::from_bytes(&bytes?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> SpaceId {
        SpaceId::from_bytes(&[n; 16]).unwrap()
    }

    fn notes(tabs: &Tabs) -> Vec<Option<u8>> {
        tabs.tabs()
            .iter()
            .map(|tab| tab.note().map(|note| note.to_bytes()[0]))
            .collect()
    }

    /// No note shows in two places, and the active tab exists.
    fn assert_one_place(tabs: &Tabs) {
        let mut seen: Vec<SpaceId> = tabs.notes().collect();
        let count = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), count, "a note is open in one place at most");
        assert!(tabs.active_index() < tabs.tabs().len());
        assert!(!tabs.tabs().is_empty());
    }

    #[test]
    fn opening_fills_the_new_tab_then_adds_tabs_after_the_active_one() {
        let mut tabs = Tabs::default();
        assert_eq!(
            tabs.open(id(1)),
            Place::Tab(0),
            "the new tab page gives way"
        );
        tabs.open(id(2));
        tabs.open(id(3));
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        tabs.activate(0);
        tabs.open(id(4));
        assert_eq!(notes(&tabs), [Some(1), Some(4), Some(2), Some(3)]);
        assert_eq!(tabs.active(), Tab::Note(id(4)));
        assert_one_place(&tabs);
    }

    #[test]
    fn opening_an_open_note_shows_its_tab_and_adds_none() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        assert_eq!(tabs.open(id(1)), Place::Tab(0));
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.tabs().len(), 3);
        tabs.open_to_side(id(2));
        assert_eq!(
            tabs.open(id(2)),
            Place::Side,
            "the side note stays to the side"
        );
        assert_eq!(notes(&tabs), [Some(1), Some(3)]);
        assert_one_place(&tabs);
    }

    #[test]
    fn closing_shows_the_right_neighbour_and_the_last_close_leaves_the_new_tab_page() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.activate(1);
        tabs.close(1);
        assert_eq!(tabs.active(), Tab::Note(id(3)), "the one to the right");
        tabs.close(1);
        assert_eq!(
            tabs.active(),
            Tab::Note(id(1)),
            "the last tab's left neighbour"
        );
        tabs.close(0);
        assert_eq!(tabs.tabs(), [Tab::New]);
        assert_eq!(tabs.active(), Tab::New);
        tabs.close(0);
        assert_eq!(tabs.tabs(), [Tab::New], "the new tab page never goes");
    }

    #[test]
    fn closing_a_tab_before_the_active_one_keeps_the_same_tab_active() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.close(0);
        assert_eq!(tabs.active(), Tab::Note(id(3)));
    }

    #[test]
    fn reopen_brings_back_the_last_closed_note_that_still_lives() {
        let mut tabs = Tabs::default();
        for n in 1..=4 {
            tabs.open(id(n));
        }
        tabs.close(0);
        tabs.close(0);
        tabs.close(0);
        assert_eq!(notes(&tabs), [Some(4)]);
        let live = |note: SpaceId| note != id(3);
        assert_eq!(tabs.reopen(live), Some(id(2)), "3 went to the Trash");
        assert_eq!(tabs.active(), Tab::Note(id(2)));
        assert_eq!(tabs.reopen(live), Some(id(1)));
        assert_eq!(tabs.reopen(live), None);
        assert_one_place(&tabs);
    }

    #[test]
    fn reopen_skips_a_note_opened_again_since() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.open(id(2));
        tabs.close(0);
        tabs.open_to_side(id(1));
        assert_eq!(tabs.reopen(|_| true), None);
        assert_one_place(&tabs);
    }

    #[test]
    fn cycling_goes_round_the_ends() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.cycle(false);
        assert_eq!(tabs.active_index(), 0);
        tabs.cycle(true);
        assert_eq!(tabs.active_index(), 2);
    }

    #[test]
    fn moving_a_tab_keeps_the_active_one() {
        let mut tabs = Tabs::default();
        for n in 1..=4 {
            tabs.open(id(n));
        }
        tabs.activate(1);
        tabs.move_tab(1, 3);
        assert_eq!(notes(&tabs), [Some(1), Some(3), Some(4), Some(2)]);
        assert_eq!(tabs.active(), Tab::Note(id(2)));
        tabs.move_tab(0, 2);
        assert_eq!(notes(&tabs), [Some(3), Some(4), Some(1), Some(2)]);
        assert_eq!(tabs.active(), Tab::Note(id(2)));
        tabs.move_tab(0, 9);
        assert_eq!(
            notes(&tabs),
            [Some(3), Some(4), Some(1), Some(2)],
            "out of range"
        );
    }

    #[test]
    fn opening_to_the_side_takes_the_tab_out_and_closing_gives_it_back_in_place() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.activate(1);
        tabs.split();
        assert_eq!(tabs.side(), Some(id(2)));
        assert_eq!(notes(&tabs), [Some(1), Some(3)]);
        assert_eq!(tabs.active(), Tab::Note(id(3)), "the neighbour shows");
        assert_one_place(&tabs);
        tabs.split();
        assert_eq!(tabs.side(), None);
        assert_eq!(
            notes(&tabs),
            [Some(1), Some(2), Some(3)],
            "back in its place"
        );
        assert_eq!(tabs.active(), Tab::Note(id(3)), "the active tab stays");
    }

    #[test]
    fn splitting_the_only_tab_leaves_the_new_tab_page() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.split();
        assert_eq!(tabs.tabs(), [Tab::New]);
        assert_eq!(tabs.side(), Some(id(1)));
        tabs.close_side();
        assert_eq!(notes(&tabs), [Some(1)], "the lone new tab page gives way");
    }

    #[test]
    fn a_second_note_to_the_side_gives_the_first_its_tab_back() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.open_to_side(id(1));
        tabs.open_to_side(id(3));
        assert_eq!(tabs.side(), Some(id(3)));
        assert_eq!(notes(&tabs), [Some(1), Some(2)]);
        tabs.open_to_side(id(9));
        assert_eq!(
            tabs.side(),
            Some(id(9)),
            "a note with no tab goes straight there"
        );
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        assert_one_place(&tabs);
    }

    #[test]
    fn closing_tabs_keeps_the_side_notes_way_back_in_step() {
        let mut tabs = Tabs::default();
        for n in 1..=4 {
            tabs.open(id(n));
        }
        tabs.open_to_side(id(3));
        tabs.close(0);
        tabs.close_side();
        assert_eq!(notes(&tabs), [Some(2), Some(3), Some(4)]);
    }

    #[test]
    fn swap_trades_the_side_note_for_the_active_tabs() {
        let mut tabs = Tabs::default();
        for n in 1..=3 {
            tabs.open(id(n));
        }
        tabs.open_to_side(id(3));
        tabs.activate(0);
        tabs.swap();
        assert_eq!(tabs.side(), Some(id(1)));
        assert_eq!(notes(&tabs), [Some(3), Some(2)]);
        assert_eq!(tabs.active(), Tab::Note(id(3)));
        assert_one_place(&tabs);
        tabs.new_tab();
        tabs.swap();
        assert_eq!(tabs.side(), None, "the new tab page takes no side note");
        assert_eq!(tabs.active(), Tab::Note(id(1)));
        assert_one_place(&tabs);
    }

    #[test]
    fn new_tab_reuses_an_open_new_tab_page() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.new_tab();
        tabs.activate(0);
        tabs.new_tab();
        assert_eq!(tabs.tabs(), [Tab::Note(id(1)), Tab::New]);
        assert_eq!(tabs.active_index(), 1);
    }

    #[test]
    fn retain_drops_trashed_notes_everywhere() {
        let mut tabs = Tabs::default();
        for n in 1..=4 {
            tabs.open(id(n));
        }
        tabs.close(3);
        tabs.open_to_side(id(1));
        tabs.activate(0);
        let live = |note: SpaceId| note != id(1) && note != id(2) && note != id(4);
        assert!(tabs.retain(live));
        assert_eq!(notes(&tabs), [Some(3)]);
        assert_eq!(tabs.side(), None);
        assert_eq!(
            tabs.reopen(live),
            None,
            "4 is gone from the reopen list too"
        );
        assert!(!tabs.retain(live), "nothing more to drop");
        assert!(tabs.retain(|_| false));
        assert_eq!(tabs.tabs(), [Tab::New]);
    }

    #[test]
    fn the_saved_state_round_trips() {
        let mut tabs = Tabs::default();
        for n in 1..=5 {
            tabs.open(id(n));
        }
        tabs.new_tab();
        tabs.open_to_side(id(2));
        tabs.activate(2);
        tabs.set_side_width(512.);
        let read = Tabs::from_json(&tabs.to_json(), |_| true);
        assert_eq!(read.tabs(), tabs.tabs());
        assert_eq!(read.active_index(), 2);
        assert_eq!(read.side(), Some(id(2)));
        assert_eq!(read.side_width(), 512.);
        let mut back = read.clone();
        back.close_side();
        assert_eq!(
            notes(&back)[1],
            Some(2),
            "the side note's way back survives too"
        );
    }

    #[test]
    fn a_restore_keeps_live_notes_once_each_and_the_active_tab_near_where_it_was() {
        let a = hex(id(1));
        let b = hex(id(2));
        let c = hex(id(3));
        let saved = json!({
            "tabs": [a, b, "nonsense", a, c, "new", "new", 7],
            "active": 4,
            "side": b,
            "side_from": 99,
            "side_width": 10.0,
        });
        let tabs = Tabs::from_json(&saved, |note| note != id(3));
        assert_eq!(tabs.tabs(), [Tab::Note(id(1)), Tab::New]);
        assert_eq!(
            tabs.active_index(),
            0,
            "the active tab was trashed, so the one before"
        );
        assert_eq!(tabs.side(), Some(id(2)), "the side note keeps its place");
        assert_eq!(
            tabs.side_width(),
            SIDE_MIN,
            "the width is held to its least"
        );
        assert_one_place(&tabs);
    }

    #[test]
    fn a_restore_of_nothing_readable_gives_the_new_tab_page() {
        for saved in [json!(null), json!({"tabs": []}), json!({"tabs": "x"})] {
            let tabs = Tabs::from_json(&saved, |_| true);
            assert_eq!(tabs, Tabs::default());
        }
        let saved = json!({"tabs": [hex(id(1))], "active": 5});
        assert_eq!(Tabs::from_json(&saved, |_| true).active_index(), 0);
    }

    #[test]
    fn ids_round_trip_through_hex() {
        assert_eq!(parse_hex(&hex(SpaceId::INBOX)), Some(SpaceId::INBOX));
        assert_eq!(parse_hex("zz"), None);
        assert_eq!(parse_hex(&"é".repeat(16)), None);
    }
}
