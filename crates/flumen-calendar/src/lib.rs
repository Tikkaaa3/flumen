//! Calendars for Flumen: reading `.ics` feeds and Google Calendar, and
//! syncing tasks with Google. Every network call is in `net`, and runs on
//! the calendar thread `service` starts, never on the app's.

pub mod event;
pub mod google;
pub mod ics;
pub mod net;
mod platform;
pub mod rrule;
pub mod service;
pub mod zone;

pub use event::{Event, Occurrence, When, occurrences};
pub use zone::{Local, Zone};
