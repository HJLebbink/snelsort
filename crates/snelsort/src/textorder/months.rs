//! The month names that `-M` reads: the names of the locale and the English abbreviations.
//!
//! The names follow `get_locale_months` of `src/lib/features/i18n/datetime.rs` of `uucore`, and the
//! match follows `month_parse` of `src/sort.rs` of `uu_sort`, both 0.10.0 (commit 28b6856d, MIT
//! license).

#![allow(
    unsafe_code,
    reason = "`nl_langinfo` of the C library returns the month names"
)]

use crate::textorder::starts_with_name;

/// The English abbreviations, January first.
const ENGLISH: [&[u8]; 12] = [
    b"JAN", b"FEB", b"MAR", b"APR", b"MAY", b"JUN", b"JUL", b"AUG", b"SEP", b"OCT", b"NOV", b"DEC",
];

/// The abbreviated month names of a locale, January first, without blanks and in upper case.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MonthNames(Vec<Vec<u8>>);

impl MonthNames {
    /// `of_system` returns the names of the locale that the environment names, or None when the C
    /// library has no name for a month. The call sets the locale of the whole process, so the call
    /// has to come before the first thread.
    #[cfg(unix)]
    pub(crate) fn of_system() -> Option<MonthNames> {
        use std::ffi::CStr;

        const ITEMS: [libc::nl_item; 12] = [
            libc::ABMON_1,
            libc::ABMON_2,
            libc::ABMON_3,
            libc::ABMON_4,
            libc::ABMON_5,
            libc::ABMON_6,
            libc::ABMON_7,
            libc::ABMON_8,
            libc::ABMON_9,
            libc::ABMON_10,
            libc::ABMON_11,
            libc::ABMON_12,
        ];
        crate::textorder::locale::take_locale(libc::LC_TIME);
        let names = ITEMS.iter().map(|&item| {
            // SAFETY: `item` is a valid item, and the text is copied before the next call.
            let name = unsafe { libc::nl_langinfo(item) };
            if name.is_null() {
                return None;
            }
            // SAFETY: the pointer is not null, and the C library returns a C string.
            let name = unsafe { CStr::from_ptr(name) }.to_bytes();
            (!name.is_empty()).then(|| cleaned(name))
        });
        names.collect::<Option<_>>().map(MonthNames)
    }

    /// Without `nl_langinfo`, `-M` reads the English abbreviations alone.
    #[cfg(not(unix))]
    pub(crate) fn of_system() -> Option<MonthNames> {
        None
    }
}

/// `cleaned` returns `name` without blanks and in upper case.
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "the names come from a C library")
)]
fn cleaned(name: &[u8]) -> Vec<u8> {
    let kept = name.iter().filter(|byte| !byte.is_ascii_whitespace());
    kept.map(u8::to_ascii_uppercase).collect()
}

/// `month_at` returns the month that `text` starts with, from 1 for January, and the length of the
/// name. The longest name of the locale wins, and the English abbreviations come after the names of
/// the locale. The case does not count.
pub(crate) fn month_at(text: &[u8], names: Option<&MonthNames>) -> Option<(u8, usize)> {
    // The first letter rules out most names.
    let first = text.first().map(u8::to_ascii_uppercase);
    let starts = |name: &[u8]| first == name.first().copied() && starts_with_name(text, name);
    let mut longest: Option<(u8, usize)> = None;
    for (month, name) in (1..).zip(names.map_or(&[][..], |names| &names.0)) {
        if starts(name) && longest.is_none_or(|(_, length)| name.len() > length) {
            longest = Some((month, name.len()));
        }
    }
    let english = || (1..).zip(ENGLISH).find(|(_, name)| starts(name));
    longest.or_else(|| english().map(|(month, name)| (month, name.len())))
}

#[cfg(test)]
mod tests {
    use super::{MonthNames, cleaned, month_at};

    #[test]
    fn the_longest_name_of_the_locale_wins_before_the_english_abbreviations() {
        let names = |names: &str| {
            MonthNames(
                names
                    .split(' ')
                    .map(|name| cleaned(name.as_bytes()))
                    .collect(),
            )
        };
        let japanese = names("1月 2月 3月 4月 5月 6月 7月 8月 9月 10月 11月 12月");
        let french = names("janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.");
        for (text, names, month) in [
            ("1月", &japanese, Some((1, 4))),
            ("11月 3", &japanese, Some((11, 5))),
            ("1", &japanese, None),
            ("", &japanese, None),
            ("mARS", &french, Some((3, 4))),
            ("MAI", &french, Some((5, 3))),
            ("juin", &french, Some((6, 4))),
            ("january", &french, Some((1, 3))),
            ("ja", &french, None),
        ] {
            assert_eq!(month_at(text.as_bytes(), Some(names)), month, "{text}");
        }
        assert_eq!(month_at(b"Dec 24", None), Some((12, 3)));
    }
}
