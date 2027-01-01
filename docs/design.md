# Design decision

The repository rests on one design decision. The code cites the decision as
"design decision D30" or "(D30)", and the number stays fixed. The code cites the
rules of [`design-rules.md`](design-rules.md) by number.

## D30. A replacement for the `sort` of uutils

`snelsort` is a drop-in replacement for the `sort` of uutils 0.10.0. uutils is a
Rust rewrite of the core command line tools, and some Linux systems install the
`sort` of uutils as `sort`. uutils `sort` is the only reference of `snelsort`. A
script keeps working when `snelsort` takes the place of uutils `sort`.

1. **Every option.** `snelsort` takes every option of uutils `sort`.
2. **Equal results.** For one input, one set of options and one locale,
   `snelsort` writes the output bytes of uutils `sort`, ends with the exit
   status of uutils `sort` and prints the messages of uutils `sort`. Where
   uutils `sort` gives no single result for one input, as for `-R` without
   `--random-source`, `snelsort` need not match the bytes.
   [`manual.md`](manual.md) lists every case where the two programs still differ,
   with the reason for each case.
3. **`clap` reads the command line**, and colors the help and the errors on a
   terminal. The texts of `--help`, `--version` and a command line error may
   differ from uutils `sort`, and the exit status after the texts does not.
4. **Faster everywhere, or at par.** On every workload of `snelsort-bench` and
   on every Linux machine, `snelsort` takes at most the time of uutils `sort`,
   with 5 % as the margin of "at par".
5. **Reusable code lives in the library.** The package `snelsort` holds a
   library and the program. The program uses the library and holds only the
   command line, the files, the messages and the exit statuses. A program that
   sorts lines with the library writes no step of `snelsort` again.
6. **Linux only.** `snelsort` also builds on other systems, so the checks of the
   project cover the code of `snelsort`.
7. **One package.** crates.io holds the package `snelsort` alone. crates.io
   takes no package that depends on an unpublished crate, so every step of the
   program is a module of the library and no crate. The version number speaks
   for the command line. The modules can change in every release.

| Part                              | Holds                                                                                           |
| --------------------------------- | ----------------------------------------------------------------------------------------------- |
| `snelsort::strsort`               | The sort of byte strings, the lines of a text, the check of an order, several threads           |
| `snelsort::textorder`             | What a line compares by: fields and keys, character filters, every order of `sort`, locales     |
| `snelsort::extsort`               | Sorting more data than memory holds: sorted runs, temporary files, merging                      |
| `snelsort::colors`                | The colors of the command line programs                                                         |
| `crates/snelsort/src/bin`         | The program                                                                                     |
| `crates/snelsort-bench`           | The benchmark                                                                                   |
| `crates/snelsort-testkit`         | The seeded generator, drawn lines, and the search for uutils `sort`                             |

**The sort functions.** `strsort` sorts through `sort_kv_unstable` of
the crate `sortnet-mlir`
([sortnet-mlir](https://github.com/HJLebbink/sortnet-mlir)), which sorts with
generated sorting networks. A large group of strings with one number sorts the
positions through `sort_unstable`. The two functions and the enum `Order` are
all that the repository takes from the crate. A slow sort function is a defect
of sortnet-mlir and gets the repair there.

**One byte string per line.** `textorder` turns each line into a key, a
byte string whose byte order is the order that the options ask for, and
`strsort` sorts the keys. So every order uses one sort, and a compare
never reads a number from the text again.

- No key is the start of another key. A zero byte of a text is written as
  `00 FF`, and a text ends with `00 00`, so a shorter text comes first and a
  line with several keys joins one part per key.
- A number is written as the sign, the exponent and the digits of the number,
  so no precision is lost.
- Without `-s` and `-u`, `snelsort` writes the whole line behind the key, and
  `-r` turns the whole order around. With `-s` or `-u`, `-r` inverts every bit
  of the key, so lines with equal keys keep the order of the input.
- The order of `-V` is not transitive: zeros in front of a number and file
  endings can turn three lines in a circle. The key holds the order of all other
  lines. The lines of a circle compare the texts, by the pairs of uutils `sort`.

**What the design meets.**

- Without AVX-512, no sorting network takes more than 64 pairs with `u64` keys.
  `sort_kv_unstable` splits a longer slice with AVX2, SVE2 and NEON, and calls
  Rust's sort for more than 32 pairs with SSE4.2. So `strsort` also has
  to win by the algorithm: each key read once, several threads, and fast reading
  and writing.
- An input already in order is the output: a sort runs the check of `-c` first.
  An input in order except near the end sorts only the end and inserts each
  line by a binary search.
- uutils `sort` orders a locale with the collator of the `icu_collator` crate.
  `snelsort` uses the `icu_collator` crate with the settings of uutils `sort`,
  and sorts the sort keys of the collator. For `-k` and `-b`, uutils `sort`
  compares texts without sort keys. The two orders can differ for a text with an
  accent that follows a blank or a punctuation and no letter. A sort of such a
  text compares the pairs of texts that uutils `sort` compares.
- `snelsort` reads the environment variables that uutils `sort` reads: `LC_ALL`,
  `LC_COLLATE`, `LC_CTYPE`, `LC_NUMERIC`, `LC_TIME`, `LANG`, `TMPDIR` and
  `_POSIX2_VERSION`, and for the colors of a message `NO_COLOR`,
  `CLICOLOR_FORCE`, `FORCE_COLOR` and `TERM` (`docs/design-rules.md`, rule 13).
- `snelsort` rewrites the old key form `+POS1 -POS2` before `clap` reads the
  line, as uutils `sort` does.
- `snelsort` obeys `-S` and writes temporary files, so a script that sorts more
  data than memory holds keeps working.

**License.** uutils, sortnet-mlir and `snelsort` are under the MIT license. Code
or message texts taken from the `uu_sort` crate name the source file and the
commit of the source file. The package holds the license text of uutils in
`LICENSE-uutils`.
