//! The quotes around a name in a message. A name with a blank or with a character that a shell reads
//! gets quotes. A name with a control character, and a name that is no text, gets escape codes.
//!
//! The crate `os_display` holds the rules. uutils `sort` writes messages with the same crate,
//! through `uucore::display`, so both programs put the same quotes around the same name. The feature
//! `unix` gives the shell style of the reference, also for bytes that are no text.

use std::ffi::OsStr;

use os_display::{Quotable, Quoted};

/// `quoted` returns the bytes of a field specification as text, always between quotes.
pub(crate) fn quoted(name: &[u8]) -> String {
    Quoted::unix_raw(name).to_string()
}

/// `shown` returns `name` as text, between quotes only for a blank or a special character.
pub fn shown(name: &OsStr) -> String {
    name.maybe_quote().to_string()
}

/// `named` returns `name` as text, always between quotes, as the reference writes an operand and a
/// folder.
pub fn named(name: &OsStr) -> String {
    name.quote().to_string()
}
