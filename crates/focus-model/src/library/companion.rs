use super::{Change, Library, Persist};
use crate::companion::{Companion, IconOffset, IconPlace, MonitorKey};
use crate::time::Timestamp;

impl<P: Persist> Library<P> {
    pub fn companion(&self) -> Companion {
        self.companion
    }

    /// The settings popover and the tray both call it.
    pub fn set_companion(&mut self, companion: Companion) {
        if self.companion != companion {
            self.companion = companion;
            self.commit(vec![Change::Companion(companion)]);
        }
    }

    /// In monitor order.
    pub fn icon_places(&self) -> impl Iterator<Item = &IconPlace> {
        self.icon_places.values()
    }

    /// Remembers where a drag left the icon on `monitor`, and makes it the
    /// latest place, the one the icon opens at. Only a drag that leaves the
    /// latest place where it was writes nothing. `placed_at` is `now`, or
    /// just past the latest when the clock went back, so the latest is
    /// never a tie.
    pub fn place_icon(&mut self, monitor: MonitorKey, at: IconOffset, now: Timestamp) {
        let latest = self
            .icon_places
            .values()
            .max_by_key(|place| place.placed_at());
        if latest.is_some_and(|place| *place.monitor() == monitor && place.offset() == at) {
            return;
        }
        let placed_at = latest.map_or(now, |place| {
            Timestamp::from_millis(
                now.as_millis()
                    .max(place.placed_at().as_millis().saturating_add(1)),
            )
        });
        let place = IconPlace::from_stored(monitor.clone(), at, placed_at);
        self.icon_places.insert(monitor, place.clone());
        self.commit(vec![Change::IconPlace(place)]);
    }
}
