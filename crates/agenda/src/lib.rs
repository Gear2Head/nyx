//! Reminders and the calendar: Turkish time phrases ("yarın saat 10'da toplantıyı hatırlat"), a
//! small SQLite store of reminders, a reader for iCalendar text, and the Turkish wording to speak
//! them. Moments are Unix seconds; every call takes "now" and the [`Zone`], so nothing here reads
//! the clock. Nothing here fetches, speaks or draws either.

mod ics;
mod phrase;
mod repeat;
mod speak;
mod store;
mod time;

pub use ics::{Calendar, Event, MAX_EVENTS, MAX_ICS, TooBig};
pub use phrase::{Claim, Miss, Said, parse};
pub use repeat::{Every, Repeat};
pub use speak::{Item, every, list, when};
pub use store::{Agenda, Cancelled, Due, Error, MAX_OPEN, MAX_TEXT, Reminder};
pub use time::{Wall, Zone};
