# Design rules

The rules are normative for all code in the repository. The code and the reviews
cite a rule by number, and the numbers are those of the repository sortnet-mlir,
so the list has gaps.

| Rule                                               | Apply when                                                   |
| -------------------------------------------------- | ------------------------------------------------------------ |
| 2. Validate once, at the edge                      | a value comes from the command line, a file or a caller      |
| 3. Pick the invariant that deletes an error        | a constructor or a parser can refuse a value                 |
| 4. A policy parameter is an enum                   | a parameter selects a policy                                 |
| 5. Match a closed set exhaustively                 | code matches on an enum of the project                       |
| 6. `Option`, not an in-band sentinel               | one value in the range would mean "absent"                   |
| 7. Start every new item private                    | a change adds any item                                       |
| 9. Pin every format with a test                    | another program or person reads the format                   |
| 10. Unsafe code stays in one module                | a step stands outside safe Rust                              |
| 11. Errors are typed variants                      | a change adds an error                                       |
| 12. Random input comes from one seeded generator   | a test or the benchmark draws a random value                 |
| 13. No environment variable configures the project | a change adds a setting, or a default for a folder or a tool |

## 2. Validate once, at the edge

A function that takes a checked type cannot receive an unchecked value. `clap`
and the parsers of `snelsort::textorder` read the command line once and return
typed values, and the code behind the parsers checks nothing again.

## 3. Pick the invariant that deletes an error

Ask which later error branch a stricter constructor would delete, and choose the
stricter constructor. `Batch::new` of `snelsort::extsort` refuses a batch below
two files, so no merge checks the count again. The invariant lives in the
constructor. A `debug_assert` in front of an unchecked step is not enough,
because a release build skips the assertion.

## 4. A policy parameter is an enum

`sort(values, Order::Descending)` reads at the call site.
`sort(values, true)` does not. A named enum also leaves room for a third case. A
bool that answers a question stays a bool: `is_sorted`.

## 5. Match a closed set exhaustively

A new case of an enum must fail the build at every place that decides something
per case, so no match on an enum of the project has a `_ =>` arm. Clippy's
`wildcard_enum_match_arm` lint enforces the rule.

## 6. `Option`, not an in-band sentinel

A sentinel lies in the range of real data, so a missing check reads as a real
value. A lookup that can find nothing returns an `Option`.

## 7. Start every new item private

The `dead_code` lint never fires on a public item, so unused public functions
pile up unseen. Declare a new item private and widen the item only for a caller
that needs the item. The `unreachable_pub` lint reports a `pub` item that no
other crate can reach.

## 9. Pin every format with a test

A format that another program or person reads gets a test in the commit that
defines the format: the messages and the exit statuses of `snelsort`, and the
columns of the results file of `snelsort-bench`.

## 10. Unsafe code stays in one module

Every crate denies `unsafe_code`. A call of the C library is the only step
outside safe Rust, and each kind of call stands in one module. The
`allow(unsafe_code)` of each such place names the reason in `reason`. Every
`unsafe` block has a `// SAFETY:` comment that names the facts that the block
relies on. Clippy's `undocumented_unsafe_blocks` lint enforces the comment.

## 11. Errors are typed variants

A caller can match a variant and act on the variant. A string allows neither. A
library returns an error enum, never a string. The program may add context to an
error at the top level.

## 12. Random input comes from one seeded generator

A failure helps only if the failure can be repeated.

- **All random input comes from `Rng` of `snelsort-testkit`**, created from an
  explicit seed.
- **A failing test prints the seed.** The seed is a constant in the code, so the
  run of the test repeats unchanged. `snelsort-bench` takes `--seed <n>` on the
  command line, and starts from `SEED` without the option.

The timer of the benchmark measures real work, so the timer reads the real
clock.

## 13. No environment variable configures the project

A setting in the shell environment does not show in the command, in the commit
or in the log. A setting is a command line option, a fixed place in the
repository, or a constant in the code. No code reads an environment variable
that the project names. Every program reads the command line with `clap`, which
prints the usage for `--help` and refuses an unknown option or a value that no
parser reads.

Variables of other programs stay. Such a variable is input from the system or
output for another program, and holds no setting of the project.

| Variable                                                            | Reason to stay                                                                           |
| ------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `CARGO_MANIFEST_DIR`                                                | Cargo gives the variable to `env!`                                                       |
| `PATH`, `TMPDIR`                                                    | The system sets the variables. The search for uutils `sort` reads `PATH`, and `snelsort` reads `TMPDIR` as uutils `sort` does (D30) |
| `LC_ALL`, `LC_COLLATE`, `LC_CTYPE`, `LC_NUMERIC`, `LC_TIME`, `LANG` | `snelsort` reads the variables as uutils `sort` does (D30), and `snelsort-bench` sets `LC_ALL` |
| `_POSIX2_VERSION`                                                   | `snelsort` reads the variable as uutils `sort` does (D30)                                   |
| `NO_COLOR`, `CLICOLOR_FORCE`, `FORCE_COLOR`, `TERM`                 | `snelsort` colors a message by the variables, as uutils `sort` does (D30)                   |
