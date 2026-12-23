//! The open tabs and the one or two panes that show them, with no GPUI.
//!
//! Every open note has a tab in the strip, and a note is open in one tab at
//! most. The left pane, or the only one, shows a tab. While the window is
//! split the right pane shows another tab, or the recent notes to pick
//! from, so a note is never in both panes. One pane holds the keys, and the
//! tab in it is the active tab. With no tabs there is no active tab and no
//! split, and the one pane shows Home. Every verb keeps that, and
//! `from_json` repairs a saved state that breaks it.

use std::collections::HashMap;

use flumen_model::{FolderId, SpaceId};
use serde_json::{Value, json};

/// The left pane's share of the width while split, when nothing set it,
/// and how far a drag of the divider may take it.
pub const SHARE_HALF: f32 = 0.5;
pub const SHARE_MIN: f32 = 0.15;
pub const SHARE_MAX: f32 = 0.85;
/// How many closed notes `Ctrl+Shift+T` can bring back.
const CLOSED_KEPT: usize = 20;
/// How many tabs the order of use remembers.
const USED_KEPT: usize = 40;
/// The keys in the tabs file that hold the tabs a focus session hid.
const HIDDEN: &str = "hidden";
const HIDDEN_SINCE: &str = "hidden_since";
/// The right pane's value in the tabs file while it lists recent notes.
const RECENT: &str = "recent";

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

/// One of the two panes. Without a split there is only the left one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Left,
    Right,
}

impl Pane {
    pub fn other(self) -> Pane {
        match self {
            Pane::Left => Pane::Right,
            Pane::Right => Pane::Left,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Pane::Left => "left",
            Pane::Right => "right",
        }
    }
}

/// What a pane shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shows {
    /// The Home page: the only pane while no tab is open.
    Home,
    Tab(Tab),
    /// The recent notes to pick from, with New note page: the right pane
    /// while there is no other tab to show.
    Recent,
}

impl Shows {
    pub fn tab(self) -> Option<Tab> {
        match self {
            Shows::Tab(tab) => Some(tab),
            Shows::Home | Shows::Recent => None,
        }
    }

    pub fn note(self) -> Option<SpaceId> {
        self.tab().and_then(Tab::note)
    }
}

/// The tabs a focus session hid, which come back as they were when it ends.
#[derive(Clone, PartialEq, Debug)]
struct Hidden {
    tabs: Tabs,
    /// When the session started, in milliseconds. A note made since then
    /// was written during it.
    since: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Tabs {
    /// Each tab once. Empty while Home shows.
    tabs: Vec<Tab>,
    /// The left pane's tab, or the only pane's: one of `tabs`, and `None`
    /// only while there are none.
    left: Option<Tab>,
    /// While split, what the right pane shows. A tab there is one of
    /// `tabs` and never `left`. `None` while there are no tabs.
    right: Option<Shows>,
    /// The pane that holds the keys. `Left` unless split.
    keyed: Pane,
    /// The tabs in the order they last held the keys, the latest last, so
    /// Split opens the last other tab you used.
    used: Vec<Tab>,
    /// The left pane's share of the width while split.
    share: f32,
    /// The notes closed this session, the last closed last.
    closed: Vec<SpaceId>,
    /// While a focus session restricts what opens.
    hidden: Option<Box<Hidden>>,
}

impl Default for Tabs {
    fn default() -> Self {
        Tabs {
            tabs: Vec::new(),
            left: None,
            right: None,
            keyed: Pane::Left,
            used: Vec::new(),
            share: SHARE_HALF,
            closed: Vec::new(),
            hidden: None,
        }
    }
}

impl Tabs {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The tab you work in: the keyed pane's, or the left pane's while the
    /// right pane lists recent notes and has the keys. `None` on Home.
    pub fn active(&self) -> Option<Tab> {
        self.shows(self.keyed).tab().or(self.left)
    }

    pub fn active_index(&self) -> Option<usize> {
        self.index(self.active()?)
    }

    /// Where a new tab goes: after the active one, or first on Home.
    fn after_active(&self) -> usize {
        self.active_index().map_or(0, |ix| ix + 1)
    }

    pub fn keyed(&self) -> Pane {
        self.keyed
    }

    /// Whether a note closed this session waits to reopen.
    pub fn has_closed(&self) -> bool {
        !self.closed.is_empty()
    }

    pub fn is_split(&self) -> bool {
        self.right.is_some()
    }

    /// What `pane` shows. The right pane shows the recent notes while it
    /// isn't open, which nothing draws.
    pub fn shows(&self, pane: Pane) -> Shows {
        match pane {
            Pane::Left => self.left.map_or(Shows::Home, Shows::Tab),
            Pane::Right => self.right.unwrap_or(Shows::Recent),
        }
    }

    /// The pane `tab` is on screen in.
    pub fn pane_of(&self, tab: Tab) -> Option<Pane> {
        if self.left == Some(tab) {
            Some(Pane::Left)
        } else if self.right == Some(Shows::Tab(tab)) {
            Some(Pane::Right)
        } else {
            None
        }
    }

    /// The pane `note` is on screen in.
    pub fn shown(&self, note: SpaceId) -> Option<Pane> {
        self.pane_of(Tab::Note(note))
    }

    /// The pane that doesn't hold the keys, while split.
    pub fn other(&self) -> Option<Shows> {
        self.right.map(|_| self.shows(self.keyed.other()))
    }

    pub fn share(&self) -> f32 {
        self.share
    }

    pub fn set_share(&mut self, share: f32) {
        if share.is_finite() {
            self.share = share.clamp(SHARE_MIN, SHARE_MAX);
        }
    }

    pub fn index(&self, tab: Tab) -> Option<usize> {
        self.tabs.iter().position(|t| *t == tab)
    }

    /// Where `note`'s tab is in the strip.
    pub fn place(&self, note: SpaceId) -> Option<usize> {
        self.index(Tab::Note(note))
    }

    /// Whether a focus session has hidden the earlier tabs.
    pub fn is_hiding(&self) -> bool {
        self.hidden.is_some()
    }

    /// The notes a focus session hid.
    pub fn hidden_notes(&self) -> Vec<SpaceId> {
        self.hidden
            .iter()
            .flat_map(|hidden| hidden.tabs.notes())
            .collect()
    }

    /// Every note open in a tab, on screen or not.
    pub fn notes(&self) -> impl Iterator<Item = SpaceId> + '_ {
        self.tabs.iter().filter_map(|tab| tab.note())
    }

    /// Puts the tabs away for a focus session and shows only `notes`, the
    /// first of them in one pane, or Home when it has none. A session that already hid them changes
    /// nothing, so hiding twice can't lose the earlier tabs.
    pub fn hide_for_session(&mut self, notes: &[SpaceId], since: i64) {
        if self.hidden.is_some() {
            return;
        }
        let shown = Tabs {
            share: self.share,
            ..Tabs::default()
        };
        let tabs = std::mem::replace(self, shown);
        self.hidden = Some(Box::new(Hidden { tabs, since }));
        for note in notes {
            if self.place(*note).is_none() {
                let at = self.tabs.len();
                self.add(at, Tab::Note(*note));
            }
        }
    }

    /// Brings back the tabs a focus session hid, as they were, both panes
    /// with them. The session's tabs close, except each note written during
    /// it, which stays open beside them. `made_since` says which notes
    /// those are, given when the session started. Returns whether anything
    /// came back.
    pub fn bring_back(&mut self, made_since: impl Fn(SpaceId, i64) -> bool) -> bool {
        let Some(hidden) = self.hidden.take() else {
            return false;
        };
        let since = hidden.since;
        let written: Vec<SpaceId> = self
            .notes()
            .filter(|note| made_since(*note, since))
            .collect();
        let share = self.share;
        *self = hidden.tabs;
        self.share = share;
        for note in written {
            if self.place(note).is_some() {
                continue;
            }
            let at = self.tabs.len();
            self.add(at, Tab::Note(note));
        }
        self.drop_lone_new();
        true
    }

    /// A new tab page with nothing else open gives way to the tabs added
    /// beside it.
    fn drop_lone_new(&mut self) {
        if self.tabs.len() > 1
            && self.tabs[0] == Tab::New
            && self.left == Some(Tab::New)
            && self.right.is_none()
        {
            self.remove(0);
        }
    }

    /// Shows `note` where you work: in the pane that has it on screen,
    /// which takes the keys, else in the keyed pane. A note with no tab
    /// gets one after the active tab, or takes the new tab page's place
    /// when the keyed pane shows it, and is the first tab from Home.
    /// Returns the pane it shows in.
    pub fn open(&mut self, note: SpaceId) -> Pane {
        let tab = Tab::Note(note);
        if let Some(pane) = self.pane_of(tab) {
            self.give_keys(pane);
            return pane;
        }
        self.closed.retain(|closed| *closed != note);
        if self.index(tab).is_none() {
            if self.shows(self.keyed) == Shows::Tab(Tab::New) {
                self.replace(Tab::New, tab);
                self.touch(tab);
                return self.keyed;
            }
            self.add(self.after_active(), tab);
        }
        self.put(self.keyed, tab);
        self.keyed
    }

    /// Gives the tab a note has, adding one after the active tab when it
    /// has none, without showing it, unless it is the only tab.
    pub fn ensure_tab(&mut self, note: SpaceId) -> Tab {
        let tab = Tab::Note(note);
        if self.index(tab).is_none() {
            self.closed.retain(|closed| *closed != note);
            self.add(self.after_active(), tab);
        }
        tab
    }

    /// Shows the new tab page where you work: the one already open, or a
    /// new one after the active tab.
    pub fn new_tab(&mut self) {
        match self.index(Tab::New) {
            Some(ix) => self.activate(ix),
            None => {
                self.add(self.after_active(), Tab::New);
                self.put(self.keyed, Tab::New);
            }
        }
    }

    /// A click on tab `ix`: a tab on screen gives its pane the keys, and
    /// any other shows in the pane you work in. The tab it replaces stays
    /// in the strip.
    pub fn activate(&mut self, ix: usize) {
        let Some(&tab) = self.tabs.get(ix) else {
            return;
        };
        match self.pane_of(tab) {
            Some(pane) => self.give_keys(pane),
            None => self.put(self.keyed, tab),
        }
    }

    /// Gives `pane` the keys, as a click in it does.
    pub fn give_keys(&mut self, pane: Pane) {
        if pane == Pane::Right && self.right.is_none() {
            return;
        }
        self.keyed = pane;
        if let Some(tab) = self.shows(pane).tab() {
            self.touch(tab);
        }
    }

    /// The next tab, or with `back` the one before, round the ends, as a
    /// click on it. Nothing on Home.
    pub fn cycle(&mut self, back: bool) {
        let len = self.tabs.len();
        let Some(from) = self.active_index() else {
            return;
        };
        let to = match back {
            true => (from + len - 1) % len,
            false => (from + 1) % len,
        };
        self.activate(to);
    }

    /// Closes tab `ix`. Closing the tab of the only pane shows the one to
    /// its right, or to its left when it was the last, and closing the last
    /// tab of all shows Home. Closing the tab of one of two panes ends the
    /// split: the other pane fills the window and takes the keys.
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

    /// `Ctrl+W`: closes the tab you work in, or the recent notes when they
    /// have the keys, which ends the split. Nothing on Home.
    pub fn close_keyed(&mut self) {
        if self.shows(self.keyed) == Shows::Recent {
            self.unsplit();
        } else if let Some(ix) = self.active_index() {
            self.close(ix);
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

    /// Moves tab `from` to `to`. What each pane shows stays.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
    }

    /// Moves `tab` into the gap before tab `gap`, or after the last when
    /// `gap` is the strip's length, as a drop on the strip does.
    pub fn move_to_gap(&mut self, tab: Tab, gap: usize) {
        let Some(from) = self.index(tab) else {
            return;
        };
        let gap = gap.min(self.tabs.len());
        let to = if gap > from { gap - 1 } else { gap };
        self.move_tab(from, to);
    }

    /// The split button and `Ctrl+\`. On: the note you are in stays where
    /// it is with the keys, and the right pane opens the last other tab you
    /// used, or the recent notes when there is no other tab. Off: the
    /// other pane closes and you stay in the note you work in. The tab
    /// order never changes. Home has nothing to split.
    pub fn toggle_split(&mut self) {
        if self.right.is_some() {
            self.unsplit();
            return;
        }
        let Some(left) = self.left else {
            return;
        };
        let right = match self.last_other(left) {
            Some(tab) => Shows::Tab(tab),
            None => Shows::Recent,
        };
        self.right = Some(right);
        self.keyed = Pane::Left;
    }

    /// Ends the split, keeping the note you work in on screen.
    pub fn unsplit(&mut self) {
        if let (Pane::Right, Some(Shows::Tab(tab))) = (self.keyed, self.right) {
            self.left = Some(tab);
        }
        self.right = None;
        self.keyed = Pane::Left;
    }

    /// **Close this pane**: the split ends, the other pane fills the window
    /// with the keys, and the closed pane's tab stays in the strip.
    pub fn close_pane(&mut self, pane: Pane) {
        if pane == Pane::Left
            && let Some(Shows::Tab(right)) = self.right
        {
            self.left = Some(right);
        }
        self.right = None;
        self.keyed = Pane::Left;
    }

    /// The tab that last held the keys, other than `not`, else the nearest
    /// neighbour of the left pane's tab.
    fn last_other(&self, not: Tab) -> Option<Tab> {
        let free = |tab: &Tab| *tab != not && self.index(*tab).is_some();
        self.used.iter().rev().copied().find(free).or_else(|| {
            let ix = self.index(self.left?)?;
            let next = self.tabs.get(ix + 1).copied().filter(free);
            next.or_else(|| self.tabs[..ix].iter().rev().copied().find(|tab| free(tab)))
        })
    }

    /// A drop on `pane` while split: a tab on screen in the other pane
    /// swaps the two, and any other tab shows there, its old one staying in
    /// the strip. The pane takes the keys. Without a split it opens in the
    /// one pane.
    pub fn drop_on(&mut self, pane: Pane, tab: Tab) {
        if self.index(tab).is_none() {
            return;
        }
        if self.right.is_none() {
            self.put(Pane::Left, tab);
            return;
        }
        match self.pane_of(tab) {
            Some(at) if at == pane => {}
            Some(_) => {
                if !self.swap() {
                    return;
                }
            }
            None => self.set(pane, tab),
        }
        self.give_keys(pane);
    }

    /// A drop on the page's right part, or **Open beside**: without a split
    /// the window splits with `tab` on the right, and the left pane keeps
    /// its note, or when `tab` was that note shows the last other tab.
    /// While split, `tab` shows in the pane you don't work in. Either way
    /// `tab` takes the keys. Returns false when there is nothing to put
    /// beside it, as with one tab open.
    pub fn open_beside(&mut self, tab: Tab) -> bool {
        if self.index(tab).is_none() {
            return false;
        }
        if self.right.is_some() {
            let pane = match self.pane_of(tab) {
                Some(at) if at != self.keyed => at,
                _ => self.keyed.other(),
            };
            self.drop_on(pane, tab);
            return self.pane_of(tab) == Some(pane);
        }
        if self.left == Some(tab) {
            let Some(other) = self.last_other(tab) else {
                return false;
            };
            self.left = Some(other);
        }
        self.right = Some(Shows::Tab(tab));
        self.give_keys(Pane::Right);
        true
    }

    /// **Move to the other pane** in a tab's menu: a tab on screen moves to
    /// the other pane, swapping with what is there, and any other tab
    /// shows beside the one you work in. The tab takes the keys.
    pub fn move_to_other_pane(&mut self, tab: Tab) -> bool {
        match (self.right, self.pane_of(tab)) {
            (Some(_), Some(at)) => {
                self.drop_on(at.other(), tab);
                self.pane_of(tab) == Some(at.other())
            }
            _ => self.open_beside(tab),
        }
    }

    /// Trades the two panes' notes. With the recent notes on the right, the
    /// left pane's note moves there and the left shows the last other tab.
    /// Returns false when nothing could move.
    pub fn swap(&mut self) -> bool {
        let (Some(left), Some(right)) = (self.left, self.right) else {
            return false;
        };
        let Some(other) = right.tab().or_else(|| self.last_other(left)) else {
            return false;
        };
        self.right = Some(Shows::Tab(left));
        self.left = Some(other);
        self.keyed = self.keyed.other();
        true
    }

    /// Drops every note `live` refuses, as a note moved to the Trash leaves
    /// its tab and the reopen list. Returns whether anything left.
    pub fn retain(&mut self, live: impl Fn(SpaceId) -> bool) -> bool {
        let mut changed = false;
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
        if let Some(hidden) = &mut self.hidden {
            changed |= hidden.tabs.retain(live);
        }
        changed
    }

    /// Drops notes no longer allowed in the active restricted focus session
    /// without disturbing the pre-session tabs stored in `self.hidden`.
    pub fn retain_session_tabs(&mut self, allowed: impl Fn(SpaceId) -> bool) -> bool {
        if self.hidden.is_none() {
            return false;
        }
        let mut changed = false;
        let mut ix = 0;
        while ix < self.tabs.len() {
            match self.tabs[ix] {
                Tab::Note(note) if !allowed(note) => {
                    self.remove(ix);
                    changed = true;
                }
                _ => ix += 1,
            }
        }
        self.closed.retain(|note| allowed(*note));
        changed
    }

    /// Shows `tab` in `pane` and gives that pane the keys. A tab on screen
    /// in the other pane gives that pane the keys instead, so a note is
    /// never in both.
    fn put(&mut self, pane: Pane, tab: Tab) {
        match self.pane_of(tab) {
            Some(at) => self.give_keys(at),
            None => {
                self.set(pane, tab);
                self.give_keys(pane);
            }
        }
    }

    /// Shows a tab that is on no pane in `pane`. A tab already on screen
    /// stays where it is, in every build, so a note is never in both panes.
    fn set(&mut self, pane: Pane, tab: Tab) {
        if self.pane_of(tab).is_some() {
            return;
        }
        match pane {
            Pane::Right if self.right.is_some() => self.right = Some(Shows::Tab(tab)),
            Pane::Left | Pane::Right => self.left = Some(tab),
        }
    }

    /// Notes that `tab` held the keys last.
    fn touch(&mut self, tab: Tab) {
        self.used.retain(|t| *t != tab);
        self.used.push(tab);
        if self.used.len() > USED_KEPT {
            self.used.remove(0);
        }
    }

    /// Puts `with` where `tab` is, in the strip, on screen, and in the
    /// order of use.
    fn replace(&mut self, tab: Tab, with: Tab) {
        if let Some(ix) = self.index(tab) {
            self.tabs[ix] = with;
        }
        if self.left == Some(tab) {
            self.left = Some(with);
        }
        if self.right == Some(Shows::Tab(tab)) {
            self.right = Some(Shows::Tab(with));
        }
        for used in &mut self.used {
            if *used == tab {
                *used = with;
            }
        }
    }

    /// Puts `tab` into the strip. From Home it shows, so there is never a
    /// strip with tabs and no tab on screen.
    fn add(&mut self, at: usize, tab: Tab) {
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.left.get_or_insert(tab);
    }

    /// Takes tab `ix` out. A tab on screen in one of two panes ends the
    /// split, and the other pane fills the window with the keys. The only
    /// pane's tab gives way to its right neighbour, or its left, or to Home
    /// when it was the last tab of all.
    fn remove(&mut self, ix: usize) -> Tab {
        let pane = self.pane_of(self.tabs[ix]);
        let tab = self.tabs.remove(ix);
        self.used.retain(|t| *t != tab);
        if let Some(pane) = pane {
            if pane == Pane::Left {
                let neighbour = self.tabs.get(ix).or(self.tabs.last()).copied();
                self.left = self.right.and_then(Shows::tab).or(neighbour);
            }
            self.right = None;
            self.keyed = Pane::Left;
        }
        tab
    }

    /// What the tabs file holds. The reopen list stays with the session. On
    /// Home the list is empty and the places are 0, which 1.0.5 and before
    /// read as nothing open.
    pub fn to_json(&self) -> Value {
        let ix = |tab: Tab| self.index(tab).unwrap_or_default();
        let mut value = json!({
            "tabs": self.tabs.iter().map(|tab| match tab {
                Tab::Note(id) => hex(*id),
                Tab::New => "new".to_owned(),
            }).collect::<Vec<_>>(),
            "active": self.active_index().unwrap_or_default(),
            "left": self.left.map_or(0, ix),
            "right": match self.right {
                None => Value::Null,
                Some(shows) => shows.tab().map_or(RECENT.into(), |tab| ix(tab).into()),
            },
            "keyed": self.keyed.key(),
            "used": self.used.iter().filter_map(|tab| self.index(*tab)).collect::<Vec<_>>(),
            "share": self.share,
        });
        if let Some(hidden) = &self.hidden {
            value[HIDDEN] = hidden.tabs.to_json();
            value[HIDDEN_SINCE] = hidden.since.into();
        }
        value
    }

    /// Reads what `to_json` wrote, keeping only the notes `live` allows,
    /// each once. Anything it can't read, and a file with no tab left to
    /// show, gives Home. A file from
    /// before the split was two panes holds the note to the side out of
    /// the strip, which comes back as the right pane's tab.
    pub fn from_json(value: &Value, live: impl Fn(SpaceId) -> bool + Copy) -> Tabs {
        let mut tabs = Tabs::default();
        let Some(list) = value.get("tabs").and_then(Value::as_array) else {
            return tabs;
        };
        // A file from before focus sessions has neither key.
        tabs.hidden = value.get(HIDDEN).map(|hidden| {
            Box::new(Hidden {
                tabs: Tabs::from_json(hidden, live),
                since: value
                    .get(HIDDEN_SINCE)
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::MAX),
            })
        });
        // Where each saved tab went, if it was kept.
        let mut kept: Vec<Tab> = Vec::new();
        let mut at: Vec<Option<usize>> = Vec::with_capacity(list.len());
        for tab in list {
            let tab = match tab.as_str() {
                Some("new") => Some(Tab::New),
                Some(text) => parse_hex(text).filter(|note| live(*note)).map(Tab::Note),
                None => None,
            };
            match tab {
                Some(tab) if !kept.contains(&tab) => {
                    at.push(Some(kept.len()));
                    kept.push(tab);
                }
                Some(tab) => at.push(kept.iter().position(|t| *t == tab)),
                None => at.push(None),
            }
        }
        let read_ix = |key: &str| value.get(key).and_then(Value::as_u64).map(|n| n as usize);
        let side = value
            .get("side")
            .and_then(Value::as_str)
            .and_then(parse_hex)
            .filter(|note| live(*note) && !kept.contains(&Tab::Note(*note)));
        if let Some(note) = side {
            let from = read_ix("side_from").unwrap_or(kept.len()).min(kept.len());
            kept.insert(from, Tab::Note(note));
            for slot in at.iter_mut().flatten() {
                if *slot >= from {
                    *slot += 1;
                }
            }
        }
        if kept.is_empty() {
            return tabs;
        }
        // The saved tab at `ix`, or the nearest kept one before it.
        let near = |ix: usize| {
            at[..(ix + 1).min(at.len())]
                .iter()
                .rev()
                .find_map(|kept| *kept)
        };
        let exactly = |ix: usize| at.get(ix).copied().flatten();
        let left_ix = read_ix("left")
            .or_else(|| read_ix("active"))
            .and_then(near)
            .unwrap_or(0)
            .min(kept.len() - 1);
        tabs.tabs = kept;
        tabs.left = Some(tabs.tabs[left_ix]);
        tabs.right = match value.get("right") {
            Some(Value::String(text)) if text == RECENT => Some(Shows::Recent),
            Some(right) => right
                .as_u64()
                .and_then(|ix| exactly(ix as usize))
                .map(|ix| Shows::Tab(tabs.tabs[ix])),
            None => side.map(|note| Shows::Tab(Tab::Note(note))),
        };
        if tabs.right.is_some_and(|right| right.tab() == tabs.left) {
            tabs.right = None;
        }
        if tabs.right.is_some() && value.get("keyed").and_then(Value::as_str) == Some("right") {
            tabs.keyed = Pane::Right;
        }
        if let Some(used) = value.get("used").and_then(Value::as_array) {
            for ix in used.iter().filter_map(Value::as_u64) {
                if let Some(ix) = exactly(ix as usize) {
                    let tab = tabs.tabs[ix];
                    tabs.touch(tab);
                }
            }
        }
        if let Some(share) = value.get("share").and_then(Value::as_f64) {
            tabs.set_share(share as f32);
        }
        tabs
    }
}

/// Each open note's zoom, which goes with the note into any pane, as the
/// tabs file holds it: note ids in hex to zoom levels.
pub fn zooms_to_json(zooms: &HashMap<SpaceId, f32>) -> Value {
    let mut sorted: Vec<(String, f32)> = zooms
        .iter()
        .filter(|(_, zoom)| zoom.is_finite() && **zoom > 0.)
        .map(|(id, zoom)| (hex(*id), *zoom))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut map = serde_json::Map::new();
    for (id, zoom) in sorted {
        map.insert(id, json!(zoom));
    }
    Value::Object(map)
}

/// Reads what `zooms_to_json` wrote, skipping what it can't read.
pub fn zooms_from_json(value: Option<&Value>) -> HashMap<SpaceId, f32> {
    let Some(map) = value.and_then(Value::as_object) else {
        return HashMap::new();
    };
    map.iter()
        .filter_map(|(id, zoom)| {
            let zoom = zoom.as_f64()? as f32;
            (zoom.is_finite() && zoom > 0.).then_some((parse_hex(id)?, zoom))
        })
        .collect()
}

/// The notes a New action made, as the tabs file holds them: note ids in
/// hex to the folder each was made in, or null.
pub fn made_new_to_json(marks: &HashMap<SpaceId, Option<FolderId>>) -> Value {
    let mut sorted: Vec<(String, Value)> = marks
        .iter()
        .map(|(id, folder)| {
            let folder = folder.map_or(Value::Null, |folder| {
                Value::String(
                    folder
                        .to_bytes()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect(),
                )
            });
            (hex(*id), folder)
        })
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Object(sorted.into_iter().collect())
}

/// Reads what `made_new_to_json` wrote, skipping what it can't read.
pub fn made_new_from_json(value: Option<&Value>) -> Vec<(SpaceId, Option<FolderId>)> {
    let Some(map) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(id, folder)| {
            let folder = match folder {
                Value::Null => None,
                Value::String(text) => Some(FolderId::parse_str(text)?),
                _ => return None,
            };
            Some((parse_hex(id)?, folder))
        })
        .collect()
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

    fn note(n: u8) -> Tab {
        Tab::Note(id(n))
    }

    fn notes(tabs: &Tabs) -> Vec<Option<u8>> {
        tabs.tabs()
            .iter()
            .map(|tab| tab.note().map(|note| note.to_bytes()[0]))
            .collect()
    }

    fn shown(tabs: &Tabs, pane: Pane) -> Option<u8> {
        tabs.shows(pane).note().map(|note| note.to_bytes()[0])
    }

    /// Each tab once, the panes on tabs in the strip, never one note in
    /// both, and the keys on a pane that is open. With no tabs, Home alone.
    fn assert_sound(tabs: &Tabs) {
        let list = tabs.tabs();
        for (ix, tab) in list.iter().enumerate() {
            assert!(!list[ix + 1..].contains(tab), "a tab once: {list:?}");
        }
        assert!(tabs.used.iter().all(|tab| list.contains(tab)));
        let Some(left) = tabs.left else {
            assert_home(tabs);
            return;
        };
        assert!(list.contains(&left), "the left pane's tab is in the strip");
        if let Some(Shows::Tab(right)) = tabs.right {
            assert!(
                list.contains(&right),
                "the right pane's tab is in the strip"
            );
            assert_ne!(right, left, "a note is never in both panes");
        }
        if tabs.right.is_none() {
            assert_eq!(tabs.keyed, Pane::Left);
        }
        let active = tabs.active_index().unwrap();
        assert_eq!(list.get(active).copied(), tabs.active());
    }

    /// No tab open: Home fills the one pane.
    fn assert_home(tabs: &Tabs) {
        assert_eq!(tabs.tabs(), []);
        assert_eq!(tabs.shows(Pane::Left), Shows::Home);
        assert!(!tabs.is_split());
        assert_eq!(tabs.keyed(), Pane::Left);
        assert_eq!((tabs.active(), tabs.active_index()), (None, None));
        assert!(tabs.used.is_empty());
    }

    /// Tabs 1 to `n`, opened in order, the last one shown.
    fn open_n(n: u8) -> Tabs {
        let mut tabs = Tabs::default();
        for k in 1..=n {
            tabs.open(id(k));
        }
        tabs
    }

    #[test]
    fn opening_fills_the_new_tab_then_adds_tabs_after_the_active_one() {
        let mut tabs = Tabs::default();
        tabs.new_tab();
        assert_eq!(tabs.tabs(), [Tab::New]);
        assert_eq!(tabs.open(id(1)), Pane::Left, "the new tab page gives way");
        tabs.open(id(2));
        tabs.open(id(3));
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        tabs.activate(0);
        tabs.open(id(4));
        assert_eq!(notes(&tabs), [Some(1), Some(4), Some(2), Some(3)]);
        assert_eq!(tabs.active(), Some(note(4)));
        assert_sound(&tabs);
    }

    #[test]
    fn opening_an_open_note_shows_its_tab_and_adds_none() {
        let mut tabs = open_n(3);
        assert_eq!(tabs.open(id(1)), Pane::Left);
        assert_eq!(tabs.active_index(), Some(0));
        assert_eq!(tabs.tabs().len(), 3);
        assert_sound(&tabs);
    }

    #[test]
    fn closing_shows_the_right_neighbour_and_the_last_close_shows_home() {
        let mut tabs = open_n(3);
        tabs.activate(1);
        tabs.close(1);
        assert_eq!(tabs.active(), Some(note(3)), "the one to the right");
        tabs.close(1);
        assert_eq!(
            tabs.active(),
            Some(note(1)),
            "the last tab's left neighbour"
        );
        tabs.close(0);
        assert_home(&tabs);
        tabs.new_tab();
        assert_eq!(tabs.tabs(), [Tab::New]);
        assert_eq!(tabs.active(), Some(Tab::New));
        assert_sound(&tabs);
        tabs.close_keyed();
        assert_home(&tabs);
    }

    #[test]
    fn closing_the_last_tab_beside_the_recent_notes_shows_home() {
        for pane in [Pane::Left, Pane::Right] {
            let mut tabs = open_n(1);
            tabs.toggle_split();
            tabs.give_keys(pane);
            tabs.close(0);
            assert_home(&tabs);
        }
    }

    #[test]
    fn no_verb_but_opening_changes_home() {
        let verbs: [fn(&mut Tabs); 17] = [
            |tabs| tabs.close(0),
            Tabs::close_keyed,
            |tabs| tabs.cycle(false),
            |tabs| tabs.cycle(true),
            |tabs| tabs.activate(0),
            Tabs::toggle_split,
            Tabs::unsplit,
            |tabs| tabs.close_pane(Pane::Left),
            |tabs| tabs.give_keys(Pane::Right),
            |tabs| tabs.move_tab(0, 1),
            |tabs| tabs.move_to_gap(note(1), 0),
            |tabs| tabs.drop_on(Pane::Right, note(1)),
            |tabs| assert!(!tabs.open_beside(note(1))),
            |tabs| assert!(!tabs.move_to_other_pane(note(1))),
            |tabs| assert!(!tabs.swap()),
            |tabs| assert_eq!(tabs.reopen(|_| true), None),
            |tabs| assert!(!tabs.retain(|_| false)),
        ];
        for verb in verbs {
            let mut tabs = Tabs::default();
            verb(&mut tabs);
            assert_eq!(tabs, Tabs::default());
        }
    }

    #[test]
    fn a_note_opened_from_home_is_the_only_tab() {
        let ways: [fn(&mut Tabs); 4] = [
            |tabs| {
                tabs.open(id(1));
            },
            |tabs| {
                let tab = tabs.ensure_tab(id(1));
                assert!(!tabs.open_beside(tab), "nothing to be beside");
            },
            |tabs| {
                let tab = tabs.ensure_tab(id(1));
                tabs.move_to_gap(tab, 0);
                tabs.drop_on(Pane::Left, tab);
            },
            |tabs| {
                tabs.closed.push(id(1));
                assert_eq!(tabs.reopen(|_| true), Some(id(1)));
            },
        ];
        for way in ways {
            let mut tabs = Tabs::default();
            way(&mut tabs);
            assert_eq!(tabs.tabs(), [note(1)]);
            assert_eq!(tabs.shows(Pane::Left), Shows::Tab(note(1)));
            assert!(!tabs.is_split());
            assert_sound(&tabs);
        }
    }

    #[test]
    fn closing_a_tab_before_the_active_one_keeps_the_same_tab_active() {
        let mut tabs = open_n(3);
        tabs.close(0);
        assert_eq!(tabs.active(), Some(note(3)));
    }

    #[test]
    fn reopen_brings_back_the_last_closed_note_that_still_lives() {
        let mut tabs = open_n(4);
        tabs.close(0);
        tabs.close(0);
        tabs.close(0);
        assert_eq!(notes(&tabs), [Some(4)]);
        let live = |note: SpaceId| note != id(3);
        assert_eq!(tabs.reopen(live), Some(id(2)), "3 went to the Trash");
        assert_eq!(tabs.active(), Some(note(2)));
        assert_eq!(tabs.reopen(live), Some(id(1)));
        assert_eq!(tabs.reopen(live), None);
        assert_sound(&tabs);
    }

    #[test]
    fn reopen_skips_a_note_opened_again_since() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.open(id(2));
        tabs.close(0);
        tabs.open(id(1));
        assert_eq!(tabs.reopen(|_| true), None);
        assert_sound(&tabs);
    }

    #[test]
    fn cycling_goes_round_the_ends() {
        let mut tabs = open_n(3);
        tabs.cycle(false);
        assert_eq!(tabs.active_index(), Some(0));
        tabs.cycle(true);
        assert_eq!(tabs.active_index(), Some(2));
    }

    #[test]
    fn moving_a_tab_keeps_the_active_one() {
        let mut tabs = open_n(4);
        tabs.activate(1);
        tabs.move_tab(1, 3);
        assert_eq!(notes(&tabs), [Some(1), Some(3), Some(4), Some(2)]);
        assert_eq!(tabs.active(), Some(note(2)));
        tabs.move_tab(0, 2);
        assert_eq!(notes(&tabs), [Some(3), Some(4), Some(1), Some(2)]);
        assert_eq!(tabs.active(), Some(note(2)));
        tabs.move_tab(0, 9);
        assert_eq!(
            notes(&tabs),
            [Some(3), Some(4), Some(1), Some(2)],
            "out of range"
        );
    }

    #[test]
    fn a_drop_on_the_strip_lands_in_the_gap_split_or_not() {
        let mut tabs = open_n(4);
        tabs.move_to_gap(note(1), 3);
        assert_eq!(notes(&tabs), [Some(2), Some(3), Some(1), Some(4)]);
        tabs.move_to_gap(note(4), 0);
        assert_eq!(notes(&tabs), [Some(4), Some(2), Some(3), Some(1)]);
        tabs.move_to_gap(note(2), 4);
        assert_eq!(notes(&tabs), [Some(4), Some(3), Some(1), Some(2)]);
        tabs.move_to_gap(note(3), 2);
        assert_eq!(
            notes(&tabs),
            [Some(4), Some(3), Some(1), Some(2)],
            "its own gap"
        );
        tabs.toggle_split();
        let (left, right) = (tabs.shows(Pane::Left), tabs.shows(Pane::Right));
        tabs.move_to_gap(note(4), 4);
        assert_eq!(notes(&tabs), [Some(3), Some(1), Some(2), Some(4)]);
        assert_eq!(
            (tabs.shows(Pane::Left), tabs.shows(Pane::Right)),
            (left, right)
        );
        assert_sound(&tabs);
    }

    #[test]
    fn split_three_times_leaves_the_same_tabs_and_you_in_the_same_note() {
        let mut tabs = open_n(4);
        tabs.activate(1);
        tabs.activate(3);
        tabs.activate(1);
        let order = notes(&tabs);
        tabs.toggle_split();
        assert!(tabs.is_split());
        assert_eq!(notes(&tabs), order, "split never changes the tab order");
        assert_eq!(
            tabs.active(),
            Some(note(2)),
            "you stay in your note, with the keys"
        );
        assert_eq!(shown(&tabs, Pane::Left), Some(2), "it stays on the left");
        assert_eq!(
            shown(&tabs, Pane::Right),
            Some(4),
            "the last other tab you used"
        );
        assert_sound(&tabs);
        tabs.toggle_split();
        assert!(!tabs.is_split());
        assert_eq!(notes(&tabs), order);
        assert_eq!(tabs.active(), Some(note(2)));
        tabs.toggle_split();
        assert_eq!(notes(&tabs), order);
        assert_eq!(tabs.active(), Some(note(2)));
        assert_eq!(tabs.keyed(), Pane::Left);
        assert_eq!(shown(&tabs, Pane::Right), Some(4));
        assert_sound(&tabs);
    }

    #[test]
    fn split_with_one_tab_lists_recent_notes_on_the_right() {
        let mut tabs = open_n(1);
        tabs.toggle_split();
        assert_eq!(tabs.shows(Pane::Right), Shows::Recent);
        assert_eq!(tabs.active(), Some(note(1)));
        assert_eq!(notes(&tabs), [Some(1)]);
        assert_sound(&tabs);
        tabs.give_keys(Pane::Right);
        assert_eq!(
            tabs.active(),
            Some(note(1)),
            "the recent notes have no tab of their own"
        );
        tabs.open(id(2));
        assert_eq!(
            shown(&tabs, Pane::Right),
            Some(2),
            "a note picked there opens there"
        );
        assert_eq!(tabs.keyed(), Pane::Right);
        assert_eq!(notes(&tabs), [Some(1), Some(2)]);
        assert_sound(&tabs);
    }

    #[test]
    fn split_off_keeps_the_note_you_work_in() {
        let mut tabs = open_n(3);
        tabs.toggle_split();
        tabs.give_keys(Pane::Right);
        let right = tabs.active().unwrap();
        tabs.toggle_split();
        assert_eq!(tabs.active(), Some(right));
        assert_eq!(tabs.shows(Pane::Left), Shows::Tab(right));
        assert_sound(&tabs);
    }

    #[test]
    fn a_tab_click_opens_in_the_pane_you_work_in_and_a_shown_tab_takes_the_keys() {
        let mut tabs = open_n(4);
        tabs.activate(0);
        tabs.toggle_split();
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(4))
        );
        tabs.activate(3);
        assert_eq!(
            tabs.keyed(),
            Pane::Right,
            "a tab on screen gives its pane the keys"
        );
        assert_eq!(shown(&tabs, Pane::Left), Some(1));
        tabs.activate(1);
        assert_eq!(
            shown(&tabs, Pane::Right),
            Some(2),
            "it opens in the pane you work in"
        );
        assert_eq!(shown(&tabs, Pane::Left), Some(1));
        assert_eq!(
            notes(&tabs),
            [Some(1), Some(2), Some(3), Some(4)],
            "4 stays a tab"
        );
        tabs.open(id(1));
        assert_eq!(
            tabs.keyed(),
            Pane::Left,
            "opening a shown note gives its pane the keys"
        );
        assert_eq!(shown(&tabs, Pane::Right), Some(2));
        tabs.open(id(9));
        assert_eq!(
            shown(&tabs, Pane::Left),
            Some(9),
            "a new note opens where you work"
        );
        assert_eq!(notes(&tabs), [Some(1), Some(9), Some(2), Some(3), Some(4)]);
        assert_sound(&tabs);
    }

    #[test]
    fn cycling_while_split_never_puts_a_note_in_both_panes() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        for _ in 0..7 {
            tabs.cycle(false);
            assert_sound(&tabs);
        }
        for _ in 0..5 {
            tabs.cycle(true);
            assert_sound(&tabs);
        }
    }

    #[test]
    fn a_drop_on_a_pane_shows_the_tab_there_and_the_replaced_note_stays_a_tab() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.drop_on(Pane::Right, note(2));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Right);
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        tabs.drop_on(Pane::Left, note(3));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(3), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Left);
        tabs.drop_on(Pane::Left, note(3));
        assert_eq!(
            shown(&tabs, Pane::Left),
            Some(3),
            "a drop on its own pane changes nothing"
        );
        assert_sound(&tabs);
    }

    #[test]
    fn a_drop_of_one_panes_tab_on_the_other_swaps_them() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.drop_on(Pane::Right, note(1));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(3), Some(1))
        );
        assert_eq!(
            tabs.active(),
            Some(note(1)),
            "the dropped note keeps the keys"
        );
        tabs.drop_on(Pane::Right, note(3));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(3))
        );
        assert_eq!(tabs.active(), Some(note(3)));
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        assert_sound(&tabs);
    }

    #[test]
    fn a_drop_without_a_split_opens_here_or_beside() {
        let mut tabs = open_n(3);
        tabs.drop_on(Pane::Left, note(1));
        assert!(!tabs.is_split());
        assert_eq!(
            tabs.active(),
            Some(note(1)),
            "dropped on the rest, it opens in place"
        );
        assert!(tabs.open_beside(note(2)));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Right);
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        assert_sound(&tabs);
    }

    #[test]
    fn the_shown_tab_dropped_beside_moves_right_and_the_last_other_tab_takes_the_left() {
        let mut tabs = open_n(3);
        tabs.activate(1);
        tabs.activate(0);
        assert!(tabs.open_beside(note(1)));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(2), Some(1))
        );
        assert_eq!(tabs.active(), Some(note(1)));
        assert_sound(&tabs);
        let mut one = open_n(1);
        assert!(
            !one.open_beside(note(1)),
            "with one tab there is nothing to put beside it"
        );
        assert!(!one.is_split());
        assert_sound(&one);
    }

    #[test]
    fn open_beside_while_split_uses_the_pane_you_dont_work_in() {
        let mut tabs = open_n(4);
        tabs.activate(0);
        tabs.toggle_split();
        assert!(tabs.open_beside(note(2)));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Right);
        assert!(tabs.open_beside(note(3)));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(3), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Left);
        assert!(
            tabs.open_beside(note(3)),
            "the note you work in moves across"
        );
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(2), Some(3))
        );
        assert_sound(&tabs);
    }

    #[test]
    fn move_to_the_other_pane_swaps_or_splits() {
        let mut tabs = open_n(3);
        assert!(tabs.move_to_other_pane(note(1)));
        assert!(tabs.is_split());
        assert_eq!(shown(&tabs, Pane::Right), Some(1));
        let left = shown(&tabs, Pane::Left);
        assert!(tabs.move_to_other_pane(note(1)));
        assert_eq!(shown(&tabs, Pane::Left), Some(1));
        assert_eq!(shown(&tabs, Pane::Right), left);
        assert_eq!(tabs.active(), Some(note(1)));
        assert_sound(&tabs);
        let mut recent = open_n(2);
        recent.close(0);
        recent.toggle_split();
        assert_eq!(recent.shows(Pane::Right), Shows::Recent);
        assert!(
            !recent.move_to_other_pane(note(2)),
            "nothing could take its place"
        );
        assert_sound(&recent);
    }

    #[test]
    fn closing_the_right_panes_tab_ends_the_split() {
        let mut tabs = open_n(2);
        tabs.toggle_split();
        tabs.drop_on(Pane::Right, note(1));
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(2), Some(1))
        );
        tabs.close(0);
        assert!(!tabs.is_split(), "closing a shown tab ends the split");
        tabs.open(id(3));
        tabs.toggle_split();
        tabs.unsplit();
        assert_sound(&tabs);
    }

    #[test]
    fn closing_a_shown_tab_ends_the_split_and_the_other_pane_fills_the_window() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.close(0);
        assert!(!tabs.is_split());
        assert_eq!(
            tabs.active(),
            Some(note(3)),
            "the right pane's note fills the window"
        );
        assert_eq!(tabs.keyed(), Pane::Left);
        assert_sound(&tabs);
        tabs.toggle_split();
        let right = tabs.shows(Pane::Right).tab().unwrap();
        tabs.give_keys(Pane::Left);
        tabs.close(tabs.index(right).unwrap());
        assert!(!tabs.is_split());
        assert_eq!(tabs.active(), Some(note(3)), "the left pane keeps its note");
        assert_sound(&tabs);
    }

    #[test]
    fn ctrl_w_closes_the_tab_you_work_in_or_the_recent_notes() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.give_keys(Pane::Right);
        tabs.close_keyed();
        assert_eq!(notes(&tabs), [Some(1), Some(2)]);
        assert!(!tabs.is_split());
        assert_eq!(tabs.active(), Some(note(1)));
        let mut one = open_n(1);
        one.toggle_split();
        one.give_keys(Pane::Right);
        one.close_keyed();
        assert!(!one.is_split());
        assert_eq!(notes(&one), [Some(1)], "the recent notes go, the tab stays");
        assert_sound(&one);
    }

    #[test]
    fn closing_a_pane_keeps_its_tab_and_the_other_pane_fills_the_window() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.close_pane(Pane::Left);
        assert!(!tabs.is_split());
        assert_eq!(tabs.active(), Some(note(3)));
        assert_eq!(
            notes(&tabs),
            [Some(1), Some(2), Some(3)],
            "the closed pane's tab stays"
        );
        tabs.toggle_split();
        tabs.give_keys(Pane::Right);
        tabs.close_pane(Pane::Right);
        assert_eq!(tabs.active(), Some(note(3)), "the left pane takes the keys");
        assert_sound(&tabs);
    }

    #[test]
    fn swapping_with_the_recent_notes_brings_in_another_tab() {
        let mut tabs = open_n(1);
        tabs.toggle_split();
        let tab = tabs.ensure_tab(id(2));
        assert_eq!(tab, note(2));
        assert_eq!(
            tabs.shows(Pane::Right),
            Shows::Recent,
            "a row dropped on the strip"
        );
        assert!(tabs.swap());
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(2), Some(1))
        );
        assert_sound(&tabs);
    }

    #[test]
    fn setting_a_shown_tab_in_the_other_pane_changes_nothing() {
        let mut tabs = open_n(3);
        tabs.activate(0);
        tabs.toggle_split();
        let before = tabs.clone();
        tabs.set(Pane::Right, note(1));
        tabs.set(Pane::Left, note(3));
        assert_eq!(tabs, before);
        assert_sound(&tabs);
    }

    #[test]
    fn closing_a_tab_off_screen_keeps_both_panes() {
        let mut tabs = open_n(4);
        tabs.activate(0);
        tabs.toggle_split();
        tabs.close(1);
        assert!(tabs.is_split());
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(1), Some(4))
        );
        assert_sound(&tabs);
    }

    #[test]
    fn new_tab_opens_in_the_pane_you_work_in_and_reuses_an_open_new_tab_page() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.new_tab();
        tabs.activate(0);
        tabs.new_tab();
        assert_eq!(tabs.tabs(), [note(1), Tab::New]);
        assert_eq!(tabs.active_index(), Some(1));
        let mut split = open_n(3);
        split.activate(0);
        split.toggle_split();
        split.give_keys(Pane::Right);
        split.new_tab();
        assert_eq!(split.shows(Pane::Right), Shows::Tab(Tab::New));
        assert_eq!(shown(&split, Pane::Left), Some(1));
        split.open(id(7));
        assert_eq!(
            shown(&split, Pane::Right),
            Some(7),
            "the note takes the new tab page's place"
        );
        assert_eq!(notes(&split), [Some(1), Some(2), Some(3), Some(7)]);
        assert_sound(&split);
    }

    #[test]
    fn retain_drops_trashed_notes_everywhere_and_the_last_one_leaves_home() {
        let mut tabs = open_n(4);
        tabs.close(3);
        tabs.activate(0);
        tabs.toggle_split();
        let live = |note: SpaceId| note != id(1) && note != id(2) && note != id(4);
        assert!(tabs.retain(live));
        assert_eq!(notes(&tabs), [Some(3)]);
        assert!(!tabs.is_split(), "the trashed left note ends the split");
        assert_eq!(
            tabs.reopen(live),
            None,
            "4 is gone from the reopen list too"
        );
        assert!(!tabs.retain(live), "nothing more to drop");
        assert!(tabs.retain(|_| false));
        assert_home(&tabs);
    }

    #[test]
    fn the_saved_state_round_trips_with_both_panes_and_the_keys() {
        let mut tabs = open_n(5);
        tabs.new_tab();
        tabs.activate(1);
        tabs.toggle_split();
        tabs.drop_on(Pane::Right, note(4));
        tabs.set_share(0.62);
        let read = Tabs::from_json(&tabs.to_json(), |_| true);
        assert_eq!(read.tabs(), tabs.tabs());
        assert_eq!(read.shows(Pane::Left), tabs.shows(Pane::Left));
        assert_eq!(read.shows(Pane::Right), tabs.shows(Pane::Right));
        assert_eq!(
            read.keyed(),
            Pane::Right,
            "the keys in the pane you were in"
        );
        assert_eq!(read.active(), Some(note(4)));
        assert_eq!(read.share(), 0.62);
        assert_eq!(read.used, tabs.used, "the order of use survives too");
        assert_sound(&read);
        let mut recent = open_n(1);
        recent.toggle_split();
        let read = Tabs::from_json(&recent.to_json(), |_| true);
        assert_eq!(read.shows(Pane::Right), Shows::Recent);
    }

    #[test]
    fn a_restore_keeps_live_notes_once_each_and_the_panes_near_where_they_were() {
        let a = hex(id(1));
        let b = hex(id(2));
        let c = hex(id(3));
        let saved = json!({
            "tabs": [a, b, "nonsense", a, c, "new", "new", 7],
            "left": 4,
            "right": 1,
            "keyed": "right",
            "share": 10.0,
        });
        let tabs = Tabs::from_json(&saved, |note| note != id(3));
        assert_eq!(tabs.tabs(), [note(1), note(2), Tab::New]);
        assert_eq!(
            shown(&tabs, Pane::Left),
            Some(1),
            "the left was trashed, so the one before"
        );
        assert_eq!(shown(&tabs, Pane::Right), Some(2));
        assert_eq!(tabs.keyed(), Pane::Right);
        assert_eq!(tabs.share(), SHARE_MAX, "the share is held to its most");
        assert_sound(&tabs);
        let both = json!({"tabs": [a, b], "left": 1, "right": 1, "keyed": "right"});
        let tabs = Tabs::from_json(&both, |_| true);
        assert!(!tabs.is_split(), "one note in both panes is no split");
        assert_sound(&tabs);
        let gone = json!({"tabs": [a, b], "left": 0, "right": 1, "keyed": "right"});
        let tabs = Tabs::from_json(&gone, |note| note != id(2));
        assert!(!tabs.is_split(), "the right note is gone");
        assert_eq!(tabs.keyed(), Pane::Left);
        assert_sound(&tabs);
    }

    #[test]
    fn a_tabs_file_from_the_side_pane_brings_the_side_note_back_as_the_right_pane() {
        let saved = json!({"tabs": [hex(id(1)), hex(id(3))], "active": 1, "side": hex(id(2)), "side_from": 1, "side_width": 420.0});
        let tabs = Tabs::from_json(&saved, |_| true);
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3)]);
        assert_eq!(
            (shown(&tabs, Pane::Left), shown(&tabs, Pane::Right)),
            (Some(3), Some(2))
        );
        assert_eq!(tabs.keyed(), Pane::Left);
        assert_sound(&tabs);
    }

    #[test]
    fn a_restore_of_nothing_to_show_gives_home() {
        let gone = json!({"tabs": [hex(id(1)), hex(id(2))], "left": 1, "right": 0});
        for saved in [json!(null), json!({"tabs": []}), json!({"tabs": "x"}), gone] {
            let tabs = Tabs::from_json(&saved, |_| false);
            assert_eq!(tabs, Tabs::default());
            assert_home(&tabs);
        }
        let saved = json!({"tabs": [hex(id(1))], "active": 5});
        assert_eq!(Tabs::from_json(&saved, |_| true).active_index(), Some(0));
    }

    /// 1.0.5 and before take the list as an array and the places as numbers,
    /// and show their new tab page for an empty list.
    #[test]
    fn home_survives_a_restart_in_a_file_earlier_versions_read() {
        let mut tabs = open_n(1);
        tabs.set_share(0.4);
        tabs.close(0);
        let saved = tabs.to_json();
        assert_eq!(
            saved,
            json!({"tabs": [], "active": 0, "left": 0, "right": null, "keyed": "left", "used": [], "share": 0.4_f32})
        );
        assert_home(&Tabs::from_json(&saved, |_| true));
    }

    #[test]
    fn a_saved_new_tab_page_comes_back_as_a_tab() {
        let saved = json!({"tabs": ["new"], "active": 0, "left": 0, "right": null, "keyed": "left", "used": [0], "share": 0.5});
        let tabs = Tabs::from_json(&saved, |_| true);
        assert_eq!(tabs.tabs(), [Tab::New]);
        assert_eq!(tabs.active(), Some(Tab::New));
        assert_sound(&tabs);
    }

    /// Tabs 1 to 4 split with 2 on the left and 4 on the right, the keys on
    /// the right, and a reopen list.
    fn working_tabs() -> Tabs {
        let mut tabs = open_n(5);
        tabs.close(4);
        tabs.activate(1);
        tabs.toggle_split();
        tabs.drop_on(Pane::Right, note(4));
        tabs.set_share(0.4);
        tabs
    }

    #[test]
    fn a_session_hides_the_tabs_and_shows_only_its_notes() {
        let mut tabs = working_tabs();
        tabs.hide_for_session(&[id(2), id(7)], 1000);
        assert_eq!(notes(&tabs), [Some(2), Some(7)]);
        assert_eq!(tabs.active(), Some(note(2)), "the first one shows");
        assert!(!tabs.is_split(), "the split is hidden with the tabs");
        assert_eq!(tabs.share(), 0.4);
        assert_eq!(tabs.reopen(|_| true), None, "the reopen list stays hidden");
        assert!(tabs.is_hiding());
        assert_sound(&tabs);
    }

    #[test]
    fn ending_the_session_brings_the_tabs_and_both_panes_back_as_they_were() {
        let before = working_tabs();
        let mut tabs = before.clone();
        tabs.hide_for_session(&[id(2), id(7)], 1000);
        tabs.toggle_split();
        tabs.activate(1);
        tabs.close(0);
        assert!(tabs.bring_back(|_, _| false));
        assert_eq!(tabs, before);
        assert!(!tabs.bring_back(|_, _| false), "nothing more to bring back");
    }

    #[test]
    fn notes_written_during_the_session_stay_open_beside_the_earlier_tabs() {
        let mut tabs = working_tabs();
        tabs.hide_for_session(&[id(2)], 1000);
        tabs.open(id(8));
        tabs.open(id(9));
        tabs.bring_back(|note, since| since == 1000 && note == id(8));
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(3), Some(4), Some(8)]);
        assert_eq!(tabs.active(), Some(note(4)), "the earlier keyed pane");
        assert_eq!(shown(&tabs, Pane::Left), Some(2));
        assert_sound(&tabs);
    }

    #[test]
    fn a_written_note_takes_the_place_of_a_lone_new_tab_page() {
        let mut tabs = Tabs::default();
        tabs.new_tab();
        tabs.hide_for_session(&[id(2)], 1000);
        tabs.open(id(8));
        tabs.bring_back(|note, _| note == id(8));
        assert_eq!(notes(&tabs), [Some(8)]);
        assert_eq!(tabs.active_index(), Some(0));
        assert_sound(&tabs);
    }

    #[test]
    fn a_session_with_no_notes_shows_home_and_gives_the_tabs_back() {
        let before = working_tabs();
        let mut tabs = before.clone();
        tabs.hide_for_session(&[], 1000);
        assert_home(&tabs);
        assert!(tabs.is_hiding());
        let mut read = Tabs::from_json(&tabs.to_json(), |_| true);
        assert_home(&read);
        assert!(read.is_hiding(), "Home over the hidden tabs, restarted");
        read.bring_back(|_, _| false);
        assert_eq!(notes(&read), notes(&before));
        tabs.bring_back(|_, _| false);
        assert_eq!(tabs, before);
    }

    #[test]
    fn a_session_started_on_home_ends_on_home_or_on_what_was_written() {
        let mut tabs = Tabs::default();
        tabs.hide_for_session(&[id(2)], 1000);
        assert_eq!(tabs.tabs(), [note(2)]);
        let mut written = tabs.clone();
        assert!(tabs.bring_back(|_, _| false));
        assert_home(&tabs);
        written.open(id(8));
        written.open(id(9));
        written.bring_back(|note, _| note != id(2));
        assert_eq!(notes(&written), [Some(8), Some(9)]);
        assert_eq!(written.active(), Some(note(8)));
        assert_sound(&written);
    }

    #[test]
    fn hiding_twice_keeps_the_first_tabs() {
        let before = working_tabs();
        let mut tabs = before.clone();
        tabs.hide_for_session(&[id(2)], 1000);
        tabs.hide_for_session(&[id(7)], 2000);
        assert_eq!(notes(&tabs), [Some(2)]);
        tabs.bring_back(|_, _| false);
        assert_eq!(tabs, before);
    }

    #[test]
    fn hidden_tabs_survive_a_restart() {
        let before = working_tabs();
        let mut tabs = before.clone();
        tabs.hide_for_session(&[id(2), id(7)], 1000);
        let text = tabs.to_json().to_string();
        let mut read = Tabs::from_json(&serde_json::from_str(&text).unwrap(), |_| true);
        assert_eq!(notes(&read), [Some(2), Some(7)]);
        assert!(read.is_hiding());
        assert_eq!(read.hidden_notes().len(), 4);
        read.bring_back(|_, _| false);
        assert_eq!(notes(&read), notes(&before));
        assert_eq!(read.shows(Pane::Left), before.shows(Pane::Left));
        assert_eq!(read.shows(Pane::Right), before.shows(Pane::Right));
        assert_eq!(read.keyed(), before.keyed());
    }

    #[test]
    fn a_note_trashed_during_the_session_stays_away_when_the_tabs_return() {
        let mut tabs = working_tabs();
        tabs.hide_for_session(&[id(2)], 1000);
        assert!(tabs.retain(|note| note != id(3)));
        tabs.bring_back(|_, _| false);
        assert_eq!(notes(&tabs), [Some(1), Some(2), Some(4)]);
        assert!(tabs.is_split());
        assert_sound(&tabs);
    }

    #[test]
    fn a_restart_drops_hidden_tabs_whose_notes_are_gone() {
        let mut tabs = working_tabs();
        tabs.hide_for_session(&[id(2)], 1000);
        let mut read = Tabs::from_json(&tabs.to_json(), |note| note != id(1) && note != id(4));
        read.bring_back(|_, _| false);
        assert_eq!(notes(&read), [Some(2), Some(3)]);
        assert!(!read.is_split());
        assert_sound(&read);
    }

    #[test]
    fn a_tabs_file_from_before_sessions_loads_with_nothing_hidden() {
        let saved = json!({"tabs": [hex(id(1)), "new"], "active": 1, "side": null, "side_from": 0, "side_width": 420.0});
        let tabs = Tabs::from_json(&saved, |_| true);
        assert!(!tabs.is_hiding());
        assert_eq!(notes(&tabs), [Some(1), None]);
        assert_eq!(tabs.active_index(), Some(1));
    }

    #[test]
    fn hidden_tabs_nobody_can_read_come_back_as_home() {
        let saved = json!({"tabs": [hex(id(2))], "active": 0, "hidden": "nonsense"});
        let mut tabs = Tabs::from_json(&saved, |_| true);
        assert!(tabs.is_hiding());
        assert!(tabs.bring_back(|_, _| false));
        assert_home(&tabs);
    }

    /// Every verb, in a long fixed walk, keeps one note out of both panes.
    #[test]
    fn no_sequence_of_verbs_puts_a_note_in_both_panes() {
        let mut tabs = Tabs::default();
        let mut seed: u32 = 7;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n.max(1)
        };
        let mut homes = 0;
        for _ in 0..4000 {
            homes += usize::from(tabs.tabs().is_empty());
            let len = tabs.tabs().len() as u32;
            // On Home, a tab that isn't there, which every verb must take.
            let at = next(len) as usize;
            let any = tabs.tabs().get(at).copied().unwrap_or(note(1));
            let pane = if next(2) == 0 {
                Pane::Left
            } else {
                Pane::Right
            };
            match next(16) {
                0 => {
                    tabs.open(id(1 + next(9) as u8));
                }
                1 => tabs.activate(next(len) as usize),
                2 => tabs.close(next(len) as usize),
                3 => tabs.close_keyed(),
                4 => tabs.toggle_split(),
                5 => tabs.drop_on(pane, any),
                6 => {
                    tabs.open_beside(any);
                }
                7 => {
                    tabs.move_to_other_pane(any);
                }
                8 => {
                    tabs.swap();
                }
                9 => tabs.move_to_gap(any, next(len + 1) as usize),
                10 => tabs.cycle(next(2) == 0),
                11 => tabs.new_tab(),
                12 => tabs.give_keys(pane),
                13 => {
                    tabs.reopen(|_| true);
                }
                14 => {
                    let gone = 1 + next(9) as u8;
                    tabs.retain(|note| note != id(gone));
                }
                _ => {
                    let note = tabs.ensure_tab(id(1 + next(9) as u8));
                    tabs.open_beside(note);
                }
            }
            assert_sound(&tabs);
            let read = Tabs::from_json(&tabs.to_json(), |_| true);
            assert_sound(&read);
            assert_eq!(read.tabs(), tabs.tabs());
            assert_eq!(read.shows(Pane::Left), tabs.shows(Pane::Left));
            assert_eq!(read.right, tabs.right);
            assert_eq!(read.keyed(), tabs.keyed());
        }
        assert!(homes > 1, "the walk goes through Home ({homes} times)");
    }

    #[test]
    fn zooms_round_trip_and_skip_what_they_cant_read() {
        let zooms = HashMap::from([(id(1), 1.5), (id(2), 0.75)]);
        let read = zooms_from_json(Some(&zooms_to_json(&zooms)));
        assert_eq!(read, zooms);
        let messy =
            json!({ hex(id(3)): 2.0, "nonsense": 1.0, hex(id(4)): "big", hex(id(5)): -1.0 });
        assert_eq!(zooms_from_json(Some(&messy)), HashMap::from([(id(3), 2.0)]));
        assert!(zooms_from_json(None).is_empty());
    }

    #[test]
    fn made_new_marks_round_trip_and_skip_what_they_cant_read() {
        let folder = FolderId::from_bytes(&[9; 16]).unwrap();
        let marks = HashMap::from([(id(1), None), (id(2), Some(folder))]);
        let read: HashMap<_, _> = made_new_from_json(Some(&made_new_to_json(&marks)))
            .into_iter()
            .collect();
        assert_eq!(read, marks);
        let messy = json!({ hex(id(3)): null, "nonsense": null, hex(id(4)): 7, hex(id(5)): "zz" });
        assert_eq!(made_new_from_json(Some(&messy)), vec![(id(3), None)]);
        assert!(made_new_from_json(None).is_empty());
    }

    #[test]
    fn ids_round_trip_through_hex() {
        assert_eq!(parse_hex(&hex(SpaceId::INBOX)), Some(SpaceId::INBOX));
        assert_eq!(parse_hex("zz"), None);
        assert_eq!(parse_hex(&"é".repeat(16)), None);
    }

    #[test]
    fn retain_session_tabs_drops_detached_notes_without_touching_hidden_tabs() {
        let mut tabs = Tabs::default();
        tabs.open(id(1));
        tabs.open(id(2));
        tabs.hide_for_session(&[id(1), id(3)], 100);
        assert_eq!(tabs.tabs(), [Tab::Note(id(1)), Tab::Note(id(3))]);

        assert!(tabs.retain_session_tabs(|note| note != id(1)));
        assert_eq!(tabs.tabs(), [Tab::Note(id(3))]);
        assert!(tabs.retain_session_tabs(|_| false));
        assert_home(&tabs);

        // Pre-session tabs still come back whole when the session ends.
        assert!(tabs.bring_back(|_, _| false));
        assert_eq!(tabs.tabs(), [Tab::Note(id(1)), Tab::Note(id(2))]);
    }
}
