# Code style

The rules apply to every file in the repository: the program, the libraries, the
benchmark, the tests, the scripts and the documents. Read the rules before
writing code. [`design-rules.md`](design-rules.md) holds the numbered rules for
types, errors and settings, and [`design.md`](design.md) holds the goals.

The requirements, in order of priority:

1. **The answer of uutils `sort`.** Equal bytes, an equal exit status and an
   equal message on every input. A difference is a defect.
2. **Speed.** `snelsort` takes less time than uutils `sort`. Between two forms
   that measure equally fast, take the shorter form.
3. **Short, readable code**, and one definition of each step.

## 1. The checks

Every change passes the checks before a commit. The tests compare with uutils
`sort` 0.10.0 and run on Linux. The other checks run on every system.

| Command                                                 | Checks                             |
| ------------------------------------------------------- | ---------------------------------- |
| `cargo fmt -- --check`                                  | The layout                         |
| `cargo clippy --workspace --all-targets -- -D warnings` | The lints of `Cargo.toml`          |
| `cargo test --workspace`                                | The behavior, against uutils `sort` |

`cargo fmt --all` also formats the neighbor clone of `sortnet-mlir`, so leave
`--all` out. A change of a sort, a merge or a read also needs a run of
`snelsort-bench` before and after the change, on a quiet machine.

## 2. The reference

- **uutils `sort` decides every answer.** Find a message, a status or an order
  by a run of uutils `sort`, never from memory.
- **Code or text from uutils names the source file and the commit**, and the
  license, in the module comment.
- **No list of accepted differences.** A test compares every byte and every word
  of the two programs. An exception names one row of the table "Differences from
  the reference" in `docs/manual.md`.

## 3. The library and the program

- **The program holds the command line, the files, the messages and the exit
  statuses.** Every step that another program can use stands in the library
  `snelsort` (design decision D30).
- **A step lives once.** Before writing a step, search the library for the
  step. Code that a second place needs moves into the library in the change that
  adds the second place.
- **crates.io gets one package.** A new step is a module of the library, never a
  crate.
- **`sortnet-mlir` is used through the public interface**, as any other program
  uses the crate. A slow or wrong sort function gets the repair in
  `sortnet-mlir`.
- **A new dependency needs a reason.** Prefer the standard library to a crate,
  and a crate to a copy of the code of a crate.

## 4. Command lines

- **Every program reads the command line with `clap`**, with the derive macros.
  `clap` prints the usage for `--help`, and refuses an unknown option or a value
  that no parser reads. No program walks over the arguments by hand, with one
  exception: the old key form `+POS1 -POS2` becomes an option `-k` before `clap`
  reads the arguments, as in uutils `sort`.
- **`snelsort::colors` holds the colors that the programs share.**
- **The text of an option in `--help` is the doc comment of the field.** The
  comment says what the option does, in one line.

## 5. Rust

- **`rustfmt` sets the layout**, with the settings of `.rustfmt.toml`: lines of
  at most 100 columns. `rust-toolchain.toml` pins the Rust release, so every
  machine runs equal versions of `rustfmt` and clippy.
- **Clippy gives no warning.** Fix the cause of a warning. An `allow` stands at
  the smallest item and gives a `reason`.
- **The shortest code that does the job.** No option, type, trait, parameter or
  function that nothing uses. A helper with one caller has to make the caller
  easier to read.
- **A name says what a thing is**, in full words: `threads`, not `nt`. A short
  name is fine in a closure of one line.
- **A number that carries meaning has a name**: a constant with a doc comment. A
  literal stays where the meaning is plain, such as `0` or `2 * size`.
- **Iterate over values, not over indexes**, when the body needs no index.
- **A format string names a variable inline**: `format!("{name}")`.
- **A function fits on one screen**, about 60 lines, or splits into named steps.
- **A hot loop allocates nothing.** Code that runs once per line or per compare
  takes a buffer from the caller.
- **Every thread that ends gets a join**, through `strsort::joined`. A
  dropped handle can end the program: glibc before 2.43 reads freed memory in
  `pthread_detach` (glibc bug 19951).

## 6. Comments and names

- **Comments follow ISO 24495-1 plain language**: short full sentences in the
  active voice, one idea per sentence, no dash between clauses.
- **A comment says what the code cannot say**: a contract, an invariant, a
  reason or a measured number. A comment never repeats the code, and never tells
  how the code came to be.
- **A doc comment starts with what the item does**, in the present tense, and
  names the errors. One or two sentences are enough for most items.
- **A comment names the noun.** Words such as "it", "its", "them" and "this"
  make the reader guess.
- **US English.**

## 7. Tests

- **A test fails when the rule of the test breaks.** Break the rule once on
  purpose and see the test fail, before the commit.
- **The name of a test states the rule** as a sentence:
  `a_result_of_no_byte_leaves_the_file_of_o_unchanged`.
- **A table instead of copies.** Cases that differ in values alone stand in one
  table and one loop, and the message of the assertion names the row.
- **Expected bytes come from uutils `sort`**, not from a second program of the
  repository, because one mistake would then stand on both sides.
- **Test a limit from both sides**: one step below, on the limit, and one step
  above.
- **Random cases come from the one seeded generator** (rule 12), and a failure
  prints the seed and the command line.
- **A test that cannot run says so.** A test fails when uutils `sort` is
  missing. Never weaken, skip or delete a check to make the check pass.

## 8. Documents

- **A document says what holds now**: no date, no history, no plan. An open
  point is marked "Open:".
- **A measurement names the processor in full and the conditions of the run.**
- **A line of Markdown has at most 80 columns**, except in tables and links.
- **Text files keep LF line endings** in the repository, as `.gitattributes`
  sets, so a byte comparison compares like with like.
