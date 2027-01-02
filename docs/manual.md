# The manual of `snelsort`

The manual describes every option of `snelsort`, the use of threads and memory,
the locales, every known difference from uutils `sort`, the benchmark and the
tests. The [README](../README.md) says what `snelsort` is for, and how to install
`snelsort`.

`snelsort` is a drop-in replacement for the `sort` of uutils coreutils 0.10.0.
uutils `sort` is the reference for every behavior in the manual, and the manual
calls uutils `sort` "the reference".

| Section                                                           | Content                                                |
| ----------------------------------------------------------------- | ------------------------------------------------------ |
| [Three promises](#three-promises)                                 | What a script can rely on                              |
| [The command line](#the-command-line)                             | Every option, and examples                             |
| [Threads and memory](#threads-and-memory)                         | `--parallel`, `-S`, `-T`, and the measured peak memory |
| [Locales](#locales)                                               | The environment variables, and the order of a language |
| [Differences from the reference](#differences-from-the-reference) | Every known difference, each with a command            |
| [Speed](#speed)                                                   | The benchmark and the results                          |
| [Tests](#tests)                                                   | How the tests compare the two programs                 |
| [The name in the messages](#the-name-in-the-messages)             | The messages of a copy or a link with another name     |

## Three promises

1. `snelsort` offers the options of the reference. The two help screens list
   equal long options and equal short letters.
2. `snelsort` writes the output of the reference for every specified case: equal
   bytes on standard output, an equal file for `-o`, and an equal exit status.
   The exit status is 0 for success, 1 for a line out of order, a failed write
   or a missing option value, and 2 for another error.
3. `snelsort` takes less time than the reference on every case of the benchmark
   `snelsort-bench`. See the section "Speed".

## The command line

The usage is:

```text
snelsort [OPTION]... [FILE]...
```

With no FILE, or when FILE is `-`, `snelsort` reads standard input. Without
`-o`, `snelsort` writes the sorted text to standard output. `--version` and
`--help` answer without sorting:

```sh
$ snelsort --version
snelsort 1.0.1
$ snelsort --help
Write the sorted concatenation of all FILEs to standard output
...
```

### The options

The two tables below name every option of `snelsort --help`, each with the
letter and the long name. The first table holds the options that say how two
lines compare. The help screen names the group "Ordering options". A key of `-k`
may carry the letters of the ordering options, as `-k3,3n` does.

| Letter | Long name | Effect |
| --- | --- | --- |
| `-b` | `--ignore-leading-blanks` | Skip the blanks at the start of a key |
| `-d` | `--dictionary-order` | Compare blanks, letters and digits only |
| `-f` | `--ignore-case` | Compare lower case letters as upper case letters |
| `-g` | `--general-numeric-sort` | Compare numbers, with signs, decimals and exponents |
| `-i` | `--ignore-nonprinting` | Compare printable characters only |
| `-M` | `--month-sort` | Compare month names: unknown < JAN < ... < DEC |
| `-h` | `--human-numeric-sort` | Compare sizes with a suffix, such as 2K and 1G |
| `-n` | `--numeric-sort` | Compare whole and decimal numbers |
| `-R` | `--random-sort` | Shuffle the lines, with equal keys together |
| `-r` | `--reverse` | Write the result in reverse order |
| `-V` | `--version-sort` | Compare version numbers inside text |
|  | `--random-source=F` | Take the random bytes of `-R` from F |
|  | `--sort=WORD` | Name the order by a word: `general-numeric`, `human-numeric`, `month`, `numeric`, `version` or `random` |

The second table holds every other option:

| Letter | Long name | Effect |
| --- | --- | --- |
| `-c` | `--check=WORD` | Check that the input is sorted; report the first line out of order, or nothing with `quiet` or `silent` |
| `-C` | `--check-silent` | Check that the input is sorted, and report nothing |
| `-k` | `--key=KEYDEF` | Compare a part of the line: `F[.C][OPTS][,F[.C][OPTS]]` |
| `-m` | `--merge` | Merge files that are sorted already |
| `-o` | `--output=FILE` | Write the result to FILE |
| `-s` | `--stable` | Keep the input order of lines with equal keys |
| `-S` | `--buffer-size=SIZE` | The memory that one part of the input is sorted in |
| `-t` | `--field-separator=SEP` | The character between two fields |
| `-T` | `--temporary-directory=DIR` | A folder for temporary files |
| `-u` | `--unique` | Write only the first of the lines with equal keys |
| `-z` | `--zero-terminated` | Lines end with a zero byte, not with a newline |
|  | `--batch-size=NMERGE` | Merge at most NMERGE files at once |
|  | `--compress-program=PROG` | Compress temporary files with PROG, and read the files with `PROG -d` |
|  | `--debug` | Mark the part of each line that is compared |
|  | `--files0-from=F` | Read the file names, each ended by a zero byte, from F |
|  | `--parallel=N` | The count of sorts that run at once |
|  | `--help` | Print the help |
|  | `--version` | Print the version |

`-h` and `-V` name an order, so `--help` and `--version` have no short letter.
Every letter has the meaning that the letter has in the reference.

### An example with `-n`

`-n` compares the whole and decimal numbers at the start of the lines, so
`9` precedes `10`. Without `-n`, `snelsort` compares lines byte by byte, and
`10` precedes `9`.

```sh
$ printf '10\n9\n20\n1\n' | snelsort -n
1
9
10
20
```

### An example with `-k` and `-t`

A key is the part of the line that `snelsort` compares. `-t` names the byte that
separates the fields, and `-k` names the field or fields to compare.
`-k2,2` takes the second field alone and compares the bytes of the field:

```sh
$ printf 'x,banana,30\nx,cherry,5\nx,apple,10\n' |
  snelsort -t, -k2,2
x,apple,10
x,banana,30
x,cherry,5
```

The third field holds a number. `-k3,3n` compares the third field as a number,
and the smallest number comes first:

```sh
$ printf 'x,banana,30\nx,cherry,5\nx,apple,10\n' |
  snelsort -t, -k3,3n
x,cherry,5
x,apple,10
x,banana,30
```

### An example with `-m`

`-m` merges files that are sorted already. `-m` does not sort: a merge only
picks the next line from the fronts of the files. The merged result matches
the result of the reference.

```sh
$ printf 'apple\ncherry\n' > a.txt
$ printf 'banana\nzebra\n' > b.txt
$ snelsort -m a.txt b.txt
apple
banana
cherry
zebra
```

### An example with `-S` and `-T`

An input larger than memory is sorted in runs. A run is one piece of the input
that `snelsort` sorts in memory and writes to a temporary file. Several threads
sort and write runs at the same time. `-S` names the bytes of line text that one
run holds, and `-T` names a folder for the temporary files. The example writes
an input of 200,000 lines, sorts the input in runs of 256 KiB, and shows the
first lines of the result:

```sh
$ LC_ALL=C awk 'BEGIN{for(n=1;n<=200000;n++) printf "row%07d %d\n",
  n, (n*7919)%1000003}' > big.txt
$ mkdir -p tmp
$ snelsort -S 256K -T tmp big.txt > sorted.txt
$ LC_ALL=C head -3 sorted.txt
row0000001 7919
row0000002 15838
row0000003 23757
```

`tmp` is empty when the run ends: `snelsort` deletes the temporary files, also
when a signal ends the run.

## Threads and memory

### Threads

A run without `--parallel` starts one thread for every 8 KiB of input, and at
most eight threads. An input below 64 KiB starts no more threads than the CPUs
that the process may run on. An input whose size is not known before the read,
such as standard input behind a pipe, starts one thread for each CPU, and at
most eight.
`--parallel=N` asks for `N` threads, at most 256. A check (`-c`) of a file runs
on two threads or more, as the check of the reference does. One thread checks
the bytes of a pipe, and a file with fewer than two whole lines in the first
128 KiB.

### The size of `-S`

`-S` names the bytes of line text that one run holds. `-S` accepts the
suffixes of the reference:

| Suffix | Meaning |
| --- | --- |
| none | Kilobytes |
| `b` | Bytes: `150b` is 150 bytes, `1kb` is one kilobyte, and `2bb` is two blocks of 512 bytes |
| `k`, `K` | Multiply by 1024 |
| `m`, `M` | Multiply by 1024² |
| `g`, `G` | Multiply by 1024³ |
| `t`, `T` | Multiply by 1024⁴ |
| `P`, `E`, `Z`, `Y`, `R`, `Q` | Multiply by the next powers of 1024, in the order of the letters |
| `%` | A part of the memory of the machine. The reference divides the number by 100 first, and `snelsort` does too, so `-S 50%` names no byte at all and `-S 100%` names the whole memory |

Digits behind `0x`, `0b` or a leading `0` are hexadecimal, binary or octal.

- **Without `-S`,** `snelsort` picks a size between 512 KiB and 1 GiB from the
  size of the inputs and the free memory of the machine. A run then holds at
  least 8 MiB, which is the lower bound of the reference for an automatic
  size.
- **With `-S`,** the named size is the size that one run holds for line text.
  Above 512 MiB `snelsort` halves the size, as the reference does, and
  `snelsort` keeps the size under 1 GiB.

### Temporary files

`-T DIR` puts the temporary files in `DIR`. The option may stand several
times, and the last folder counts. Without `-T`, the temporary folder of the
system takes the files. The files stand in a new folder in `DIR` that no other
user can open. `--batch-size=NMERGE` caps the inputs that a merge holds open at
once. The smallest value is 2, and `snelsort` refuses a smaller number with the
words of the reference. `--compress-program=PROG` writes a temporary file
through `PROG` and reads the file back with `PROG -d`.

### Peak memory, measured

`snelsort` trades memory for time. The table gives the peak resident set in KiB,
the largest amount of memory that a process held at one time, as
`/usr/bin/time -v` reports the number. Each number is the median of five runs
with 16 threads on an Intel Core i9-11900K, with the output in a file, and
`snelsort` comes from commit `e55a0bf`. `en_US` stands for the locale
`en_US.UTF-8`.

| Workload      | Options                                | `snelsort`, `C` | Reference, `C` | `snelsort`, `en_US` | Reference, `en_US` |
| ------------- | -------------------------------------- | --------------: | -------------: | ------------------: | -----------------: |
| plain         |                                        |          84,976 |         67,284 |             189,816 |            131,588 |
| sorted        |                                        |          55,056 |         67,324 |              55,260 |            131,680 |
| numeric       | `-n`                                   |         127,452 |         83,272 |             127,708 |             83,576 |
| reverse       | `-r`                                   |          85,532 |         67,268 |             190,156 |            131,672 |
| unique        | `-u`                                   |          81,620 |         74,880 |             189,848 |            139,256 |
| key           | `-k 2,2`                               |         130,448 |         72,688 |             133,696 |             73,016 |
| ignore-case   | `-f`                                   |         177,888 |         67,248 |             178,200 |             67,600 |
| version       | `-V`                                   |         194,252 |         67,248 |             194,224 |             67,648 |
| stable        | `-s`                                   |          85,476 |         74,724 |             190,032 |            139,216 |
| stable-key    | `-s -k 2,2`                            |          85,380 |         80,048 |              85,988 |             80,136 |
| check         | `-c`                                   |           6,252 |          9,300 |               6,380 |              9,596 |
| merge         | `-m`                                   |          11,492 |          8,992 |              14,572 |              9,584 |
| external      | `-S 1M -T tmp`                         |          28,228 |         11,196 |              44,684 |             13,956 |
| external-gzip | `-S 1M --compress-program=gzip -T tmp` |          28,572 |         11,152 |              56,704 |             14,116 |

Every row reads one text of 340,000 lines and 51,741,180 bytes. `sorted` and
`check` read the text after a sort, and `merge` reads three sorted parts. In
every row, both programs wrote equal bytes.

- **A plain sort.** `snelsort` keeps 24 bytes for each line beside the input.
  Threads fill pieces of the output of 256 KiB, and at most eight pieces for
  each thread wait in memory for the write.
- **An order with keys.** Every order but the plain sort in the `C` locale can
  need a key for each line, such as the text with folded letters for `-f`. A
  locale such as `en_US.UTF-8` needs a sort key for each line. Where equal keys
  fall back to a compare of the whole lines, the key also holds a copy of the
  line. `-s` and `-u` avoid the copy in the `C` locale.
- **An input in order.** `snelsort` writes the input back and builds no table of
  lines.
- **An input in reverse order.** `snelsort` writes the lines from the last to the
  first and builds no table of lines. An order such as `-V` or `-R -f` is an
  exception.
- **Many equal lines.** Where a text of 16,384 lines or more holds each different
  line 64 times or more on average, `snelsort` sorts each different line once.
  Each thread then keeps a table of the different lines. On one thread, 4 times
  are enough for an order with keys.
- **Long lines.** For lines of 256 bytes or more on average, `snelsort` keeps the
  first 48 or 256 bytes of each key, and the whole keys of the lines with one
  start alone.
- **An external sort.** At least two runs stand in memory at the same time. For
  a small `-S`, each thread sorts a run, up to 8 MiB of runs together.
- **A merge.** From 8 files or 32 MiB on, the threads merge parts of the output,
  each part of 256 KiB to 4 MiB, and two parts for each thread stand in memory.
  The search for the parts also keeps samples of the lines in memory, at most
  128 MiB. One thread merges an input with more bytes of samples, a smaller
  input, compressed runs, standard input, and an order such as `-V`. Each input
  of such a merge costs two buffers of 64 KiB and a thread.

The command below writes an equal text on every run:

```sh
$ LC_ALL=C awk 'BEGIN{
    a="abcdefghijklmnopqrstuvwxyz"; s=20261210
    for(i=0;i<512;i++){ s=(s*16807)%2147483647; soup=soup substr(a,s%26+1,1) }
    for(n=1;n<=340000;n++){
      k=(n*7919)%250000
      line=sprintf("%s%06d %d pkg%d-%d.%d.%d", (k%2)?"Item":"item", k,
        (k*104729)%10000000, k%20, (k*7)%10, (k*13)%100, (k*17)%1000)
      for(w=8+k%13;w>0;w--)
        line=line " " substr(soup,(k*7+w*13)%480,3+(k*31+w*17)%10)
      print line
    }
  }' > big.txt
```

## Locales

A locale is the language and the writing conventions that a run sorts under.
`snelsort` reads the environment variables of the table. A higher row wins over
a lower row.

| Variable | Names |
| --- | --- |
| `LC_ALL` | Every locale part at once |
| `LC_COLLATE` | The collation, the ordering rules of the language |
| `LC_NUMERIC` | The decimal point and the thousands separator of a number |
| `LC_TIME` | The month names that `-M` compares |
| `LANG` | The fallback behind the other four variables |

A plain `C` run compares bytes and costs nothing beyond three environment
lookups. The order of a UTF-8 locale does not come from the C library of the
machine. The order comes from the collation data of the `icu_collator` crate,
which the reference uses too, with the settings of the reference: shifted
alternate handling and quaternary strength. So one locale name gives one order
in both programs, whatever the machine holds for the locale name.

One input sorts differently in the two locales:

```sh
$ printf 'é\ne\nE\na\nA\nz\n' | LC_ALL=C snelsort
A
E
a
e
z
é
$ printf 'é\ne\nE\na\nA\nz\n' | LC_ALL=en_US.UTF-8 snelsort
a
A
e
E
é
z
```

`LC_NUMERIC` decides which byte splits a number. `-n` in a German locale reads
`1,5` as one and a half. `-n` in the `C` locale does not:

```sh
$ printf '1,5\n1.5\n2,5\n' | LC_ALL=de_DE.UTF-8 snelsort -n
1,5
2,5
1.5
```

`LC_CTYPE` changes nothing in `snelsort`: a run reads no character classes from
the C library, and the line texts pass through as bytes.

## Differences from the reference

Both programs answer alike on every case that the options specify, except for
the cases of the table below, which are choices of `snelsort`.

| Case | The reference | `snelsort` | Reason |
| --- | --- | --- | --- |
| the language of the messages | has French texts, where the build embedded the French texts | writes every message in English | the project keeps one set of texts |
| the name of the program in messages | a message names the binary as called, as in `uusort:`, and `--version` says `sort`; called as `uusort`, the reference writes the usage line of a refusal as `Usage: uusort-usage` | the texts of `snelsort` say `snelsort` | each program says the name of the program |
| a merge with a `-T` folder that does not exist | prints the error line, at times with the report of a panicked worker thread, and ends with status 2 or on a signal | prints one error line and ends with status 2 | an error should read as an error |
| the help screen | worded for `sort`, with the colors of the reference | worded for `snelsort`, with other colors | each program words and colors the texts of the program |
| a line without a letter in the locale `fr_CA` | crashes in the library `icu_collator` 2.2.1 | sorts the line | a crash gives no answer |

Every row has a command line below that shows the difference. The commands
assume the files of the examples above, and a reference binary named `uusort`:

```sh
# The language of the messages differs only where the reference holds French
# texts. A reference binary without French texts answers in English, as
# snelsort does.
LANG=fr_FR.UTF-8 snelsort -k invalid /dev/null
LANG=fr_FR.UTF-8 uusort -k invalid /dev/null

# The name of the program differs.
snelsort --version    # snelsort 1.0.1
uusort --version      # sort (uutils coreutils) 0.10.0

# The help screen and the colors differ. Both programs color the help, and the
# two counts of color escapes differ, because the two screens color other parts.
CLICOLOR_FORCE=1 snelsort --help | cat -v | grep -o '\^\[' | wc -l
CLICOLOR_FORCE=1 uusort --help | cat -v | grep -o '\^\[' | wc -l

# An empty line in the locale of French for Canada. The reference ends with
# status 101, and snelsort writes the sorted lines.
printf 'b\n\na\n' | LC_ALL=fr_CA.UTF-8 uusort
printf 'b\n\na\n' | LC_ALL=fr_CA.UTF-8 snelsort

# The merge with a missing -T folder differs in one place. Both programs write
# one equal error line and end with status 2. On some runs the reference adds
# the report of a panicked worker thread and then dies on a signal, because
# the reader threads of the reference are still at work.
for i in 1 2 3; do
  LC_ALL=C awk -v i=$i 'BEGIN{for(n=0;n<20000;n++) printf "%06d-%d\n",
   n*3+i, i}' > part$i.txt
done
snelsort -m --batch-size=2 -T no-such-folder \
  part1.txt part2.txt part3.txt > /dev/null
uusort -m --batch-size=2 -T no-such-folder \
  part1.txt part2.txt part3.txt > /dev/null
```

## Speed

The benchmark `snelsort-bench` times `snelsort` against the reference on equal
inputs, and checks every output against the output of the reference. Build
`snelsort` first, then run:

```sh
cargo run --release -p snelsort-bench -- --locale=C,en_US.UTF-8
```

`snelsort-bench` draws plain sorts, merges, checks and one workload per ordering
option. The run above times each workload in the `C` and the `en_US.UTF-8`
locale, once on one thread and once on the default threads.

- **Locales and threads.** `--locale` picks the locales, and the default is
  `C` alone. `--threads` picks the thread counts, and the default is `1` and
  `default`.
- **One row.** Each row sorts three inputs with five rounds each, keeps the
  fastest round of every input, and averages the inputs. A workload that ends
  in a few milliseconds takes a mean of many rounds instead.
- **The programs.** `snelsort-bench` looks for the reference under the names
  `sort`, `uu-sort` and `uusort`, and times the binary `target/release/snelsort`
  when the binary exists.
- **The verdict.** The run fails when `snelsort` takes more than 5 % more time
  than the reference on a row, writes another output, or does not run.
  `--par` names another percentage.

The stored results are in `bench/results/cortex-x925-snelsort.csv` and
`bench/results/core-i9-11900k-snelsort.csv`. Each file holds one reference row
and one `snelsort` row for every combination of workload, locale and thread
count. In both files, every `snelsort` row took less time than the reference row
and wrote byte-identical output.

The rows come from commit `e55a0bf`, built with version 1.0.0 of
`sortnet-mlir`. On the Arm Cortex-X925, `taskset` held both programs on the ten
Cortex-X925 cores of the processor, so the default is ten threads for the
reference and eight threads for `snelsort`. Other programs kept up to 3.5 cores of
the processor busy. On the Intel Core i9-11900K, both programs had all 16 threads
of the processor.

"Less time" is the reference time minus the `snelsort` time, divided by the
reference time. The five smallest and the five largest margins of each processor
follow, for one thread and for the default threads. Among the smallest margins
stand workloads that barely sort: `merge` picks the next line from sorted files,
and `external-compressed` spends most of the time in `gzip`.

### Arm Cortex-X925, `bench/results/cortex-x925-snelsort.csv`

One thread, the five smallest margins:

| Workload     | Locale      | Lines     | Less time |
| ------------ | ----------- | --------- | --------- |
| merge        | C           | 1,000,000 | 23.8 %    |
| check-blanks | C           | 1,000,000 | 29.9 %    |
| tiny-numeric | en_US.UTF-8 | 16        | 32.0 %    |
| check-blanks | en_US.UTF-8 | 1,000,000 | 34.4 %    |
| tiny-fields  | en_US.UTF-8 | 16        | 34.8 %    |

One thread, the five largest margins:

| Workload      | Locale      | Lines     | Less time |
| ------------- | ----------- | --------- | --------- |
| unique        | en_US.UTF-8 | 1,000,000 | 97.2 %    |
| unique-sorted | en_US.UTF-8 | 1,000,000 | 94.1 %    |
| check-quiet   | en_US.UTF-8 | 1,000,000 | 93.0 %    |
| blank-fields  | en_US.UTF-8 | 1,000,000 | 92.9 %    |
| check         | en_US.UTF-8 | 1,000,000 | 92.8 %    |

Default threads, the five smallest margins:

| Workload           | Locale      | Lines     | Less time |
| ------------------ | ----------- | --------- | --------- |
| tiny-fields        | C           | 16        | 44.0 %    |
| small              | C           | 2,000     | 44.7 %    |
| tiny-numeric       | en_US.UTF-8 | 16        | 45.1 %    |
| random-ignore-case | C           | 1,000,000 | 45.6 %    |
| tiny               | C           | 16        | 45.6 %    |

Default threads, the five largest margins:

| Workload      | Locale      | Lines     | Less time |
| ------------- | ----------- | --------- | --------- |
| unique-sorted | en_US.UTF-8 | 1,000,000 | 97.9 %    |
| check-quiet   | en_US.UTF-8 | 1,000,000 | 97.8 %    |
| check         | en_US.UTF-8 | 1,000,000 | 97.7 %    |
| unique        | en_US.UTF-8 | 1,000,000 | 96.1 %    |
| nearly-sorted | en_US.UTF-8 | 1,000,000 | 95.2 %    |

### Intel Core i9-11900K, `bench/results/core-i9-11900k-snelsort.csv`

One thread, the five smallest margins:

| Workload            | Locale      | Lines     | Less time |
| ------------------- | ----------- | --------- | --------- |
| merge               | C           | 1,000,000 | 31.2 %    |
| external-compressed | C           | 1,000,000 | 45.7 %    |
| numeric             | en_US.UTF-8 | 1,000,000 | 53.8 %    |
| numeric             | C           | 1,000,000 | 56.5 %    |
| tiny-fields         | C           | 16        | 59.3 %    |

One thread, the five largest margins:

| Workload      | Locale      | Lines     | Less time |
| ------------- | ----------- | --------- | --------- |
| unique-sorted | en_US.UTF-8 | 1,000,000 | 97.4 %    |
| unique        | en_US.UTF-8 | 1,000,000 | 97.2 %    |
| blank-fields  | en_US.UTF-8 | 1,000,000 | 96.5 %    |
| check-quiet   | en_US.UTF-8 | 1,000,000 | 95.9 %    |
| check         | en_US.UTF-8 | 1,000,000 | 95.8 %    |

Default threads, the five smallest margins:

| Workload       | Locale      | Lines     | Less time |
| -------------- | ----------- | --------- | --------- |
| external-batch | C           | 1,000,000 | 46.1 %    |
| ignore-case    | C           | 1,000,000 | 60.7 %    |
| small          | C           | 2,000     | 61.2 %    |
| ignore-case    | en_US.UTF-8 | 1,000,000 | 61.8 %    |
| tiny-numeric   | C           | 16        | 62.4 %    |

Default threads, the five largest margins:

| Workload      | Locale      | Lines     | Less time |
| ------------- | ----------- | --------- | --------- |
| unique-sorted | en_US.UTF-8 | 1,000,000 | 99.2 %    |
| check         | en_US.UTF-8 | 1,000,000 | 98.7 %    |
| check-quiet   | en_US.UTF-8 | 1,000,000 | 98.7 %    |
| nearly-sorted | en_US.UTF-8 | 1,000,000 | 98.1 %    |
| sorted        | en_US.UTF-8 | 1,000,000 | 98.0 %    |

## Tests

The tests run on Linux and need the reference on the search path, under the
name `sort`, `uu-sort` or `uusort`. Every test runs both programs on one
command line and compares the exit status, the bytes of standard output and
the file of `-o`. Run the quick tests with:

```sh
cargo test -p snelsort
```

| Test file | Compares both programs on |
| --- | --- |
| `drawn.rs` | Drawn command lines on drawn inputs, in ten families: orders, keys, locales, ordered inputs, inputs and outputs, temporary files, a missing folder of `-T`, inputs near the edge of a read, counts of lines near a limit, and refused command lines |
| `shell.rs` | Named cases as lines of `bash`: closed and endless streams, signals, rights, odd names, the environment, and every test of the `sort` test suite of uutils |

`strict/mod.rs` holds the comparison. Both programs run under the name `sort`,
each in a new folder. The status or the signal, the two outputs and every file
have to be equal, byte for byte. The first lines of the file name the few rules
that stand between two answers.

A drawn test takes every choice from one seeded generator, so a reported case
repeats. A report names the command line, the locale and the input of the case.
An ignored test draws thirty times as many cases:

```sh
cargo test --release -p snelsort --test drawn -- --ignored
```

## The name in the messages

The messages of `snelsort` name the program by the name of the call. A copy of
the binary named `mysort` writes `mysort:` in front of an error line. The hint
about the help screen repeats the call with the folder, such as
`Try './mysort --help' for more information.` The version line and the other
texts that name the program, not the call, always say `snelsort`.
