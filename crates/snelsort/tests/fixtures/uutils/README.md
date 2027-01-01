# Input files of the `sort` tests of uutils

The folder holds the input files that `tests/by-util/test_sort.rs` of uutils coreutils gives
to `sort`. `tests/shell.rs` of the `snelsort` package reads the files, so that the `sort`
of uutils and `snelsort` sort equal bytes. `test_sort.lines` holds the tests of
`test_sort.rs`: the name of a test, a tab, and a line of the shell.

Source: <https://github.com/uutils/coreutils>, `sort` 0.10.0, commit `28b6856d`, directory
`tests/by-util/fixtures/sort/`. The files are unmodified.

The folder holds only the inputs. The `.expected` files of uutils are not copied: the run of
uutils `sort` is the expected result, so a comparison has no file of expectations that could
drift.

uutils coreutils is free and open source software under the MIT license. `LICENSE` in the
folder is the license text of the uutils repository.
