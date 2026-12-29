//! The written chat of the command bar, as far as it needs no window: whom it may ask, what is sent
//! and what never is, the answer read as it arrives, and its Markdown cut into parts to show.

pub mod history;
pub mod local;
pub mod markdown;
pub mod relay;
pub mod source;
pub mod sse;

pub use history::{Turn, messages, shown};
pub use source::{Address, Source};
pub use sse::End;
