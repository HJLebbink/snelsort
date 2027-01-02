//! The library behind the program `snelsort`, a faster drop-in replacement for the `sort` of uutils
//! coreutils.
//!
//! The command `cargo install --locked snelsort` installs the program. The
//! [manual](https://github.com/HJLebbink/snelsort/blob/master/docs/manual.md) describes the options.
//! Each module holds one step of the program:
//!
//! | Module        | Holds                                                                              |
//! | ------------- | ---------------------------------------------------------------------------------- |
//! | [`strsort`]   | The sort of byte strings, on several threads                                       |
//! | [`textorder`] | What a line compares by: fields and keys, filters, every order of `sort`, locales  |
//! | [`extsort`]   | The sort of more data than memory holds: runs, temporary files, merges             |
//! | [`colors`]    | The colors of the command line programs                                            |
//!
//! A program that sorts lines can call the modules, and writes no step of `snelsort` again.
//!
//! The version number of the package speaks for the command line of the program `snelsort`. The
//! modules serve the program, and every release can change the modules. A program that calls the
//! modules names one exact version, such as `snelsort = "=1.0.1"`.

pub mod colors;
pub mod extsort;
pub mod strsort;
pub mod textorder;
