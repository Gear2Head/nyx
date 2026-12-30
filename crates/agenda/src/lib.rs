//! Reminders and the calendar: Turkish time phrases ("yarın saat 10'da toplantıyı hatırlat"), a
//! small SQLite store of reminders, a reader for iCalendar text, and the Turkish wording to speak
//! them. Moments are Unix seconds; every call takes "now" and the [`Zone`], so nothing here reads
//! the clock. Nothing here fetches, speaks or draws either.
//!
//! What the hub does with it, never on the UI thread for [`Agenda`] and [`Calendar`]:
//! - [`Zone::local`] before each use, or again after `WM_TIMECHANGE`.
//! - [`Agenda::open`] once; say it when a broken file was set aside.
//! - [`task`] first: a sentence about the to-do list, whose items have no time and never alert.
//! - Sentences that list, cancel or ask about reminders are the hub's to tell apart first. The
//!   rest goes to [`parse`]: see [`Claim`] for whose sentence it is, ask on [`Miss::NoTime`]
//!   and when [`Said::guessed`], say why on the others.
//! - [`Agenda::add`], then confirm with [`when`] or [`every`]. An [`Error`] is never a success.
//! - Call [`Agenda::due`] at [`Agenda::next`] and also at least once a minute, so that sleep and
//!   clock changes are caught. Tell the user with [`alert`], then [`Agenda::told`];
//!   [`Agenda::snooze`] if asked.
//! - "bugün ne var": [`Agenda::upcoming`] and [`Calendar::between`], spoken by [`list`], then the
//!   to-dos of earlier days by [`left_over`].
//! - Cancel with [`Agenda::cancel`]; on [`Cancelled::Which`] ask, then [`Agenda::remove`].
//! - [`Event::link`] is the one thing of an event that may be opened, and only when the user says so.
//! - Reminder texts, event titles and places are untrusted data: speak or show, never run.

mod ics;
mod join;
mod phrase;
mod repeat;
mod speak;
mod store;
mod time;
mod todo;

pub use ics::{Calendar, Event, MAX_EVENTS, MAX_ICS, TooBig};
pub use phrase::{Claim, Miss, Said, parse, wants_reminder};
pub use repeat::{Every, Repeat};
pub use speak::{Item, MAX_ITEMS, added, alert, every, left_over, list, todos, when};
pub use store::{Agenda, Cancelled, Due, Error, MAX_OPEN, MAX_TEXT, Reminder, Todo, same_text};
pub use time::{Wall, Zone};
pub use todo::{MAX_AT_ONCE, Task, items, task};
