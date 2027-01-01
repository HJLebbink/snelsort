//! The locale of a run: the collation, the format of a number, and the month names.
//!
//! The rules follow `get_locale_from_env` of `src/lib/features/i18n/mod.rs` and
//! `get_decimal_separator` and `get_grouping_separator` of `src/lib/features/i18n/decimal.rs` of
//! `uucore`, and `detect_numeric_locale` of `src/sort.rs` of `uu_sort`, all 0.10.0 (commit
//! 28b6856d, MIT license).

use icu_decimal::provider::DecimalSymbolsV1;
use icu_locale::{Locale as LocaleTag, locale};
use icu_provider::prelude::*;

use crate::textorder::collate::Collator;
use crate::textorder::months::MonthNames;

/// The tag of a name that names no locale, which stands for the C locale.
const UNDEFINED: LocaleTag = locale!("und");

/// The parts of the locale that a run reads. The default is the C locale.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Locale {
    /// The collation, or None for the order of the bytes.
    pub collation: Option<Collator>,
    /// The format of a number of `-n`, `-h` and `-g`.
    pub numbers: NumberFormat,
    /// The month names of `-M`, or None for the English abbreviations.
    pub months: Option<MonthNames>,
}

/// The format of a number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NumberFormat {
    /// The byte between the whole part and the fraction.
    pub decimal_point: u8,
    /// The byte between groups of thousands.
    pub thousands: Option<u8>,
}

impl Default for NumberFormat {
    fn default() -> NumberFormat {
        NumberFormat {
            decimal_point: b'.',
            thousands: None,
        }
    }
}

impl Locale {
    /// `detect` returns the locale that `LC_ALL`, `LC_COLLATE`, `LC_NUMERIC`, `LC_TIME` and `LANG`
    /// name. The month names are read only for `reads_months`. Reading the names sets the locale of
    /// the whole process, so `detect` has to come before the first thread.
    pub fn detect(reads_months: bool) -> Locale {
        let time = setting("LC_TIME").filter(|_| reads_months);
        Locale {
            collation: setting("LC_COLLATE")
                .filter(|(tag, utf8)| *utf8 && *tag != UNDEFINED)
                .and_then(|(tag, _)| Collator::of(&tag)),
            numbers: setting("LC_NUMERIC").map_or_else(NumberFormat::default, numbers_of),
            months: time
                .filter(|(tag, _)| *tag != UNDEFINED)
                .and_then(|_| MonthNames::of_system()),
        }
    }
}

/// `collating_name` returns the name of the collation for the note of `--debug`, such as
/// `en_US.UTF-8`, or None for a run that compares bytes.
pub fn collating_name() -> Option<String> {
    let (tag, utf8) = setting("LC_COLLATE")?;
    utf8.then(|| format!("{}.UTF-8", tag.to_string().replace('-', "_")))
}

/// `collation_failed` tells whether the C library has no data for the collation of the run.
#[cfg(unix)]
pub fn collation_failed() -> bool {
    !take_locale(libc::LC_COLLATE)
}

/// `take_locale` sets `category` of the whole process to the locale that the environment names, and
/// tells whether the C library has the data. The call has to come before the first thread.
#[cfg(unix)]
#[allow(
    unsafe_code,
    reason = "only the C library sets the locale of the process"
)]
pub(crate) fn take_locale(category: libc::c_int) -> bool {
    // SAFETY: the empty string is a valid C string, which asks for the locale of the environment.
    !unsafe { libc::setlocale(category, c"".as_ptr()) }.is_null()
}

/// Without a C library of Unix, no collation can fail.
#[cfg(not(unix))]
pub fn collation_failed() -> bool {
    false
}

/// `setting` returns the locale of `category`: the tag, and whether the name asks for UTF-8. The
/// first of `LC_ALL`, `category` and `LANG` with a text counts.
fn setting(category: &str) -> Option<(LocaleTag, bool)> {
    let names = ["LC_ALL", category, "LANG"];
    let name = names.iter().find_map(|name| std::env::var(name).ok())?;
    let mut parts = name.split(['.', '@']);
    let tag = parts.next().unwrap_or_default().replace('_', "-");
    let encoding = parts.next().unwrap_or_default().to_lowercase();
    let tag = LocaleTag::try_from_str(&tag).unwrap_or(UNDEFINED);
    Some((tag, encoding == "utf-8" || encoding == "utf8"))
}

/// `numbers_of` returns the format of a number in the locale `tag`.
fn numbers_of((tag, utf8): (LocaleTag, bool)) -> NumberFormat {
    let mut format = NumberFormat::default();
    if tag == UNDEFINED {
        return format;
    }
    let tag = DataLocale::from(tag);
    let request = DataRequest {
        id: DataIdentifierBorrowed::for_locale(&tag),
        metadata: DataRequestMetadata::default(),
    };
    let response: Result<DataResponse<DecimalSymbolsV1>, _> =
        icu_decimal::provider::Baked.load(request);
    let Ok(response) = response else {
        return format;
    };
    let symbols = response.payload.get();
    if symbols.decimal_separator().starts_with(',') {
        format.decimal_point = b',';
    }
    format.thousands = match symbols.grouping_separator().as_bytes() {
        [byte] => Some(*byte),
        // The no-break space is one byte in a locale without UTF-8.
        [0xC2, 0xA0] if !utf8 => Some(0xA0),
        _ => None,
    };
    format
}
