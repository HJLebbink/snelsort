# snelsort

[![crates.io](https://img.shields.io/crates/v/snelsort.svg)](https://crates.io/crates/snelsort)
[![Tests](https://github.com/HJLebbink/snelsort/actions/workflows/tests.yml/badge.svg?branch=master)](https://github.com/HJLebbink/snelsort/actions/workflows/tests.yml)

**A faster drop-in replacement for the `sort` of uutils coreutils on Linux.**

`snelsort` sorts the lines of text files. `snelsort` takes the options of the
program `sort` of [uutils coreutils](https://github.com/uutils/coreutils) 0.10.0,
writes equal bytes, and ends with an equal exit status. A script that calls
uutils `sort` can call `snelsort` instead.

## Speed

The first table gives the time of some sorts of 1,000,000 lines at commit
`e55a0bf`, on an Intel Core i9-11900K with the default number of threads. `C` is
the locale that compares bytes, and `en_US` stands for the locale `en_US.UTF-8`:

| Input and options                          | Locale  | uutils `sort` | `snelsort` | Time saved |
| ------------------------------------------ | ------- | ------------: | ---------: | ---------: |
| Text                                       | `C`     |      120.2 ms |    31.8 ms |       74 % |
| Text                                       | `en_US` |      846.5 ms |    56.3 ms |       93 % |
| Text, already sorted                       | `en_US` |      753.4 ms |    15.0 ms |       98 % |
| Numbers, `-n`                              | `C`     |      170.8 ms |    44.2 ms |       74 % |
| Fields, `-t, -k2,2n -k1,1`                 | `C`     |      314.9 ms |    70.4 ms |       78 % |
| Versions, `-V`                             | `C`     |      410.4 ms |    90.0 ms |       78 % |
| Words, `-u`                                | `C`     |       64.8 ms |    11.7 ms |       82 % |
| Sorted files, `-m`                         | `C`     |       80.4 ms |    10.7 ms |       87 % |
| Text, in parts of 1 MiB, `-S 1M`           | `C`     |      145.5 ms |    26.3 ms |       82 % |

The benchmark times both programs on 40 workloads, in two locales, on one thread
and on the default number of threads. In every comparison, `snelsort` writes the
bytes of uutils `sort` and takes less time. The second table gives the time that
`snelsort` saves, as a share of the time of uutils `sort`:

| Machine              | Comparisons | Smallest saving | Median saving | Largest saving |
| -------------------- | ----------: | --------------: | ------------: | -------------: |
| Intel Core i9-11900K |         160 |          31.2 % |        83.2 % |         99.2 % |
| Arm Cortex-X925      |         160 |          23.8 % |        74.9 % |         97.9 % |

The [manual](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md#speed)
describes the benchmark.

## Install

```sh
cargo install --locked snelsort
```

The command needs Rust 1.100 or later, and writes the program `snelsort` to the
`bin` folder of Cargo, which is `~/.cargo/bin` by default. `--locked` takes the
releases of the dependencies that the tests of `snelsort` ran with.

To run `snelsort` under the name `sort`, make a link in a folder that stands in
front of `/usr/bin` in the `PATH`:

```sh
ln -s ~/.cargo/bin/snelsort ~/.local/bin/sort
```

## Use

Sort the lines of a file:

```sh
snelsort names.txt > sorted.txt
```

Sort a table by the number in the third field, where a comma separates the
fields:

```sh
$ printf 'x,banana,30\nx,cherry,5\nx,apple,10\n' | snelsort -t, -k3,3n
x,cherry,5
x,apple,10
x,banana,30
```

Show the largest folders first, and keep each line of two files once:

```sh
du -sh * | snelsort -hr
snelsort -u monday.txt tuesday.txt
```

Sort a file that is larger than the memory. `-S` names the size of the parts that
`snelsort` sorts in memory, and `-T` the folder of the temporary files:

```sh
snelsort -S 500M -T /var/tmp big.txt -o sorted.txt
```

`snelsort --help` lists every option. The
[manual](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md)
describes the options, the threads, the use of memory and the locales.

## Before a switch from `sort`

- **The reference is uutils `sort` 0.10.0.** The project does not compare
  `snelsort` with the `sort` of GNU coreutils. To see which `sort` a system has,
  run `sort --version`: uutils `sort` names uutils coreutils.
- **Five known differences.** `snelsort` writes every message in English, names
  the program `snelsort` in messages, and has other help texts. Two cases end
  with an answer or one clean error where uutils `sort` can crash. The manual
  lists [every difference with an example](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md#differences-from-the-reference).
- **More memory.** On most workloads, `snelsort` uses more memory than uutils
  `sort`. The manual has the
  [measured peak memory](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md#peak-memory-measured)
  of 14 workloads.
- **Threads.** Without `--parallel`, `snelsort` starts at most eight threads.
  `--parallel=1` sorts on one thread.
- **Linux only.** The project tests and times the program on x86-64 Linux and
  on 64-bit Arm Linux.

## How the results are checked

The tests of the program run `snelsort` and uutils `sort` on one command line, and
compare the exit status and every byte that the two programs write:

- drawn command lines on drawn inputs, over every order, keys, locales, temporary
  files and refused command lines;
- closed streams, signals, missing rights and odd file names;
- every test of the `sort` test suite of uutils.

The benchmark also compares every output.

## How `snelsort` saves time

- **Sorting networks.** `snelsort` sorts with the crate
  [sortnet-mlir](https://crates.io/crates/sortnet-mlir), which holds sorting
  networks as AVX-512, AVX2, SSE4.2, SVE2 and NEON code.
- **One read of each key.** `snelsort` turns each line into a byte string whose byte
  order is the order of the options. No compare reads a number from the text again.
- **One sort for equal lines.** Where a text repeats the lines many times, `snelsort` sorts
  each different line once, and writes each line as often as the text holds the line.
- **Threads** read, sort, merge and write at the same time.
- **Input in order.** `snelsort` checks the order first, and writes an input in order or
  in reverse order without a sort.

[docs/design.md](https://github.com/HJLebbink/snelsort/blob/master/docs/design.md)
describes the design.

## Build a checkout

```sh
git clone https://github.com/HJLebbink/snelsort
cd snelsort
cargo build --release -p snelsort
```

The program is `target/release/snelsort`. The tests need uutils `sort` 0.10.0 on
the `PATH`, under the name `sort`, `uu-sort` or `uusort`:

```sh
cargo test --workspace
```

The workflow `.github/workflows/tests.yml` runs the checks and the tests on
x86-64 Linux at GitHub.

| Path                                                                                          | Contents                                                         |
| --------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| `crates/snelsort`                                                                             | The program `snelsort`, and the library that the program uses    |
| `crates/snelsort-bench`                                                                       | The benchmark                                                    |
| `crates/snelsort-testkit`                                                                     | The parts that the tests and the benchmark share                 |
| [docs/manual.md](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md)             | The manual of the program                                        |
| [docs/design.md](https://github.com/HJLebbink/snelsort/blob/master/docs/design.md)             | The design decision that the code cites as D30                   |
| [docs/code-style.md](https://github.com/HJLebbink/snelsort/blob/master/docs/code-style.md)     | The style of the code, the comments, the tests and the documents |
| [docs/design-rules.md](https://github.com/HJLebbink/snelsort/blob/master/docs/design-rules.md) | The rules for all code, which the code cites by number           |
| [bench/README.md](https://github.com/HJLebbink/snelsort/blob/master/bench/README.md)           | The columns of the results in `bench/results/`                   |

## License

MIT, see `LICENSE-MIT`. Some steps and messages follow the source code of uutils
coreutils, so the package also holds the license text of uutils coreutils,
`LICENSE-uutils`.
