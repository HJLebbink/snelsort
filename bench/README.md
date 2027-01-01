# Benchmark results

`snelsort-bench` times `snelsort` and uutils `sort` on files and checks every
output of `snelsort` against the output of uutils `sort` (design decision D30):

```sh
cargo run --release -p snelsort-bench -- --locale=C,en_US.UTF-8 --csv <file>
```

`results/<cpu>-snelsort.csv` holds the rows of one processor. Commit the file
when a result is worth keeping.
[`../docs/manual.md`](../docs/manual.md), section "Speed", describes the workloads
and the results.

## Columns

Each row is one program on one workload.

| Column     | Meaning                                                                      |
| ---------- | ---------------------------------------------------------------------------- |
| `workload` | The name of the workload, such as `numeric`                                  |
| `options`  | The options that `sort` ran with. `{tmp}` and similar words stand for a file |
| `locale`   | The value of `LC_ALL`                                                        |
| `threads`  | The value of `--parallel`, or `default` for a run without the option         |
| `lines`    | The lines of each input                                                      |
| `seeds`    | The count of inputs that the row sorted                                      |
| `rounds`   | The timed runs on each input                                                 |
| `program`  | `uutils` or `snelsort`                                                          |
| `version`  | The first line of `--version`                                                |
| `seconds`  | The fastest round of each input, averaged over the inputs. The short workloads `tiny`, `small`, `tiny-numeric` and `tiny-fields` take the mean of the rounds |
| `result`   | `reference` for uutils `sort`. For `snelsort`: `same`, `differs` or `failed`, against the output of uutils `sort` |
