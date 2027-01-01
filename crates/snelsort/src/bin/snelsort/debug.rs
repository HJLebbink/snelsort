//! The notes that `--debug` writes about the command line before the sort. The marks under the
//! lines come from [`snelsort::textorder::Marks`].
//!
//! The words and the order of the notes follow `uu_sort` 0.10.0 (`src/sort.rs` and
//! `locales/en-US.ftl`, commit 28b6856d, MIT license).

use std::ffi::OsString;

use snelsort::textorder::fields::{Choice, Key, Order, RewrittenKey, any_has};
use snelsort::textorder::{collating_name, collation_failed, selectors};

use crate::value_in_a_message;

/// `notes` writes the notes of the run that `choice` describes. `program` is the name of the called
/// program, `arguments` are the arguments that the option parser read, and `rewritten` holds the
/// pairs of the old form `+POS1 [-POS2]` among the arguments.
pub(crate) fn notes(
    program: &str,
    choice: &Choice,
    arguments: &[OsString],
    rewritten: &[RewrittenKey],
) {
    let say = |words: String| crate::say(program, &words);
    if collation_failed() {
        say("failed to set locale".to_string());
    }
    say(match collating_name() {
        Some(name) => {
            format!("text ordering performed using \u{2018}{name}\u{2019} sorting rules")
        }
        None => "text ordering performed using simple byte comparison".to_string(),
    });
    let keys = selectors(choice);
    let old_forms = old_forms(arguments, rewritten);
    for (at, key) in keys.iter().enumerate() {
        let number = at + 1;
        for (_, words) in old_forms.iter().filter(|(place, _)| *place == number) {
            say(words.clone());
        }
        if has_no_width(key) {
            say(format!("key {number} has zero width and will be ignored"));
        } else if choice.keys.is_empty() {
            // The notes below are about the keys of `-k`.
        } else if reads_a_number(key) && key.to.is_none_or(|to| to.field > key.from.field) {
            say(format!("key {number} is numeric and spans multiple fields"));
        } else if key.order == Order::Bytes && !key.from.ignore_blanks {
            say(format!(
                "leading blanks are significant in key {number}; consider also specifying 'b'"
            ));
        }
    }
    if keys.iter().any(reads_a_number) {
        let read_as = match choice.separator {
            Some(b'.') => Some("a decimal point"),
            Some(b'-') => Some("a minus sign"),
            Some(b'+') => Some("a plus sign"),
            _ => None,
        };
        if let (Some(separator), Some(read_as)) = (choice.separator, read_as) {
            let separator = char::from(separator);
            say(format!(
                "field separator '{separator}' is treated as {read_as} in numbers"
            ));
        }
        if choice.separator != Some(b'.') {
            say("numbers use '.' as a decimal point in this locale".to_string());
        }
    }
    let last_resort = choice.has_last_resort();
    let ignored = ignored_options(choice, &keys, last_resort);
    match ignored.len() {
        0 => {}
        1 => say(format!("option '-{ignored}' is ignored")),
        _ => say(format!("options '-{ignored}' are ignored")),
    }
    if choice.global.reverse && last_resort && !keys.iter().any(|key| key.reverse) {
        say("option '-r' only applies to last-resort comparison".to_string());
    }
}

/// `old_forms` returns the note of each pair of `rewritten`, with the place of the key among the
/// keys of `arguments`, counted from one. A pair that the option parser does not read as a key has
/// no note.
fn old_forms(arguments: &[OsString], rewritten: &[RewrittenKey]) -> Vec<(usize, String)> {
    let (mut notes, mut number, mut at) = (Vec::new(), 0, 0);
    while let Some(argument) = arguments.get(at).filter(|argument| *argument != "--") {
        let text = argument.to_string_lossy();
        // The definition stands in the next argument, or behind the option in one argument.
        let apart = text == "-k" || text == "--key";
        let joined = text
            .strip_prefix("-k")
            .or_else(|| text.strip_prefix("--key="));
        let key = match apart {
            true => at + 1 < arguments.len(),
            false => joined.is_some_and(|definition| !definition.is_empty()),
        };
        at += 1 + usize::from(apart && key);
        if key {
            number += 1;
            let pair = rewritten.iter().find(|pair| pair.argument == at - 1);
            notes.extend(pair.map(|pair| (number, old_form(pair))));
        }
    }
    notes
}

/// `old_form` returns the note of one pair: the pair, and the definition of `-k` to write instead.
fn old_form(pair: &RewrittenKey) -> String {
    let from = pair.from.field;
    let start = from.saturating_add(1);
    let (old, new) = match &pair.to {
        // The message formatter reads both as numbers, and drops the plus sign.
        None => (
            value_in_a_message(&format!("+{from}")),
            value_in_a_message(&start.to_string()),
        ),
        Some(to) => (
            format!("+{from} -{}", to.field),
            format!("{start},{}", to.end_field()),
        ),
    };
    format!("obsolescent key '{old}' used; consider '-k {new}' instead")
}

/// `ignored_options` returns the letters of the global options that no key of `keys` reads, in the
/// order of the reference. `-r` also turns the last-resort compare of whole lines around, so `-r`
/// is ignored only without a `last_resort`.
fn ignored_options(choice: &Choice, keys: &[Key], last_resort: bool) -> String {
    let (global, modes) = (choice.global, choice.global.modes);
    let read = |reads: fn(&Key) -> bool| keys.iter().any(reads);
    let used = |order: Order| any_has(keys, order);
    [
        (
            global.ignore_leading_blanks,
            read(|key| key.from.ignore_blanks),
            'b',
        ),
        (global.dictionary, read(|key| key.dictionary), 'd'),
        (global.ignore_case, read(|key| key.ignore_case), 'f'),
        (
            global.ignore_nonprinting,
            read(|key| key.ignore_nonprinting),
            'i',
        ),
        (modes.general_numeric, used(Order::GeneralNumeric), 'g'),
        (modes.human_numeric, used(Order::HumanNumeric), 'h'),
        (modes.month, used(Order::Month), 'M'),
        (modes.numeric, used(Order::Numeric), 'n'),
        (modes.random, used(Order::Random), 'R'),
        (global.reverse && !last_resort, read(|key| key.reverse), 'r'),
        (modes.version, used(Order::Version), 'V'),
    ]
    .into_iter()
    .filter(|(given, read, _)| *given && !read)
    .map(|(_, _, letter)| letter)
    .collect()
}

/// `has_no_width` tells whether the end of `key` stands before the start.
fn has_no_width(key: &Key) -> bool {
    key.to.is_some_and(|to| {
        to.field < key.from.field
            || to.field == key.from.field && to.char != 0 && to.char < key.from.char
    })
}

/// `reads_a_number` tells whether `key` compares numbers.
fn reads_a_number(key: &Key) -> bool {
    matches!(
        key.order,
        Order::Numeric | Order::HumanNumeric | Order::GeneralNumeric
    )
}

#[cfg(test)]
mod tests {
    use super::old_forms;
    use snelsort::textorder::fields::rewrite_legacy_arguments;
    use std::ffi::OsString;

    /// Every row holds a command line, and the place, the pair and the new definition of each note.
    #[test]
    fn a_note_names_the_pair_the_new_definition_and_the_place_of_the_key() {
        for (line, expected) in [
            ("+0 -1 f", vec![(1, "+0 -1", "1,1")]),
            ("+1.2 -2.3 f", vec![(1, "+1 -2", "2,3")]),
            ("+0 -0 f", vec![(1, "+0 -0", "1,1")]),
            ("+0 f", vec![(1, "0", "1")]),
            ("+0.5 f", vec![(1, "0", "1")]),
            ("+0 -1.", vec![]),
            ("+0. -1", vec![]),
            ("+x -1", vec![]),
            ("+", vec![]),
            ("-1", vec![]),
            ("-- +0 -1 f", vec![]),
            ("+0 -1 f --", vec![(1, "+0 -1", "1,1")]),
            ("-k 1,1 +0 -1 f", vec![(2, "+0 -1", "1,1")]),
            ("+0 -1 -k 1,1 f", vec![(1, "+0 -1", "1,1")]),
            ("-k2,2 +0 -1 f", vec![(2, "+0 -1", "1,1")]),
            ("--key=2,2 +0 -1 f", vec![(2, "+0 -1", "1,1")]),
            (
                "+1 -2 -k 3,3 +4 -5 f",
                vec![(1, "+1 -2", "2,2"), (3, "+4 -5", "5,5")],
            ),
        ] {
            let given = ["snelsort"].into_iter().chain(line.split(' '));
            let (arguments, rewritten) =
                rewrite_legacy_arguments(given.map(OsString::from).collect());
            let expected: Vec<(usize, String)> = expected
                .into_iter()
                .map(|(number, old, new)| {
                    let words =
                        format!("obsolescent key '{old}' used; consider '-k {new}' instead");
                    (number, words)
                })
                .collect();
            assert_eq!(old_forms(&arguments, &rewritten), expected, "{line}");
        }
    }
}
