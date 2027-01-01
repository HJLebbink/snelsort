//! A regular file, read in pieces on several threads. The size of the file is known in front of the
//! first read, so the threads read different pieces, and no thread waits for the read of another
//! piece.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::strsort::lines::{self, Disorder, map_parts};
use crate::strsort::tasks;

/// The bytes that one read of an input asks for. A larger read of a file that another program cuts
/// short can return zero bytes behind the cut.
pub const READ_CHUNK: usize = 1 << 16;

/// The fewest bytes of a file for each thread that reads.
const BYTES_PER_THREAD: usize = 1 << 19;

/// The bytes of one piece of a checked file. A piece stays in the cache of one core.
const CHECKED_PIECE: u64 = 1 << 17;

/// The bytes in front of a checked piece that the first read takes, for the line in front of the
/// first line of the piece.
const BYTES_IN_FRONT: u64 = 1 << 11;

/// The fewest lines of the first piece for a check in pieces. The check of a piece also reads the
/// two lines in front of the piece, so one walk over a file of longer lines takes less time.
const LINES_OF_A_PIECE: u64 = 2;

/// `read_at` fills `buffer` with the bytes of `file` behind `offset`, and returns the count of the
/// read bytes. Only the end of the file leaves a part of `buffer` as the part stands.
///
/// # Errors
///
/// A failed read of `file`.
pub(crate) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let end = buffer.len().min(filled + READ_CHUNK);
        let (rest, place) = (&mut buffer[filled..end], offset + filled as u64);
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, rest, place);
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, rest, place);
        match read {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// `read` returns the bytes `place` of `file`, on at most `threads` threads. A file that is shorter
/// gives fewer bytes. The result has room for one byte more, the terminator of the last line.
///
/// # Errors
///
/// A failed read of `file`.
pub fn read(file: &File, place: &Range<u64>, threads: usize) -> io::Result<Vec<u8>> {
    let bytes = (place.end - place.start) as usize;
    // The system hands out zeroed pages, and each thread touches the pages of its part first.
    let mut text = vec![0; bytes + 1];
    let threads = threads.min(bytes / BYTES_PER_THREAD).max(1);
    let part = bytes.div_ceil(threads).max(1);
    let offsets = (place.start..).step_by(part);
    let parts = text[..bytes].chunks_mut(part).zip(offsets);
    let mut counts: Vec<io::Result<usize>> = (0..bytes.div_ceil(part)).map(|_| Ok(0)).collect();
    tasks::run(
        parts.zip(&mut counts),
        threads,
        |((buffer, offset), count), _| *count = read_at(file, buffer, offset),
    );
    let counts = counts.into_iter().collect::<io::Result<Vec<usize>>>()?;
    let whole = counts.iter().take_while(|&&count| count == part).count();
    text.truncate(whole * part + counts.get(whole).unwrap_or(&0));
    Ok(text)
}

/// The bytes `place` of a file, one read behind the other.
struct Bytes<'file> {
    file: &'file File,
    place: Range<u64>,
}

impl Read for Bytes<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.place.end - self.place.start).unwrap_or(usize::MAX);
        let room = buffer.len().min(left);
        let read = read_at(self.file, &mut buffer[..room], self.place.start)?;
        self.place.start += read as u64;
        Ok(read)
    }
}

/// `first_disorder` answers [`lines::first_disorder`] for the bytes `place` of `file`, on at most
/// `threads` threads. The bytes behind the last `terminator` are a line.
///
/// # Errors
///
/// A failed read of `file` in front of the first line that `find` names.
pub(crate) fn first_disorder(
    file: &File,
    place: &Range<u64>,
    terminator: u8,
    threads: usize,
    find: impl Fn(&[u8]) -> Option<usize> + Sync,
) -> io::Result<Option<Disorder>> {
    let pieces = (place.end - place.start).div_ceil(CHECKED_PIECE);
    let check = |piece: u64, buffer: &mut Vec<u8>| {
        let start = place.start + piece * CHECKED_PIECE;
        let ends = start..place.end.min(start + CHECKED_PIECE);
        check_piece(file, place, &ends, terminator, buffer, &find)
    };
    // The first lines answer for most files, without a thread.
    let (mut lines, found) = check(0, &mut Vec::new())?;
    if found.is_some() {
        return Ok(found);
    }
    if pieces > 1 && lines < LINES_OF_A_PIECE {
        let place = place.clone();
        return lines::first_disorder(Bytes { file, place }, terminator, find);
    }
    // A thread takes the next piece. The first piece with an answer ends the work, and every piece
    // in front has a thread by then.
    let (next, end) = (AtomicU64::new(1), AtomicU64::new(pieces));
    let workers = vec![(); threads.min(pieces.saturating_sub(1).try_into().unwrap_or(threads))];
    let answers = map_parts(&workers, |()| {
        let (mut buffer, mut counts) = (Vec::new(), Vec::new());
        loop {
            let piece = next.fetch_add(1, Ordering::Relaxed);
            if piece >= end.load(Ordering::Relaxed) {
                return (counts, None);
            }
            match check(piece, &mut buffer) {
                Ok((count, None)) => counts.push((piece, count)),
                answer => {
                    end.fetch_min(piece, Ordering::Relaxed);
                    return (counts, Some((piece, answer)));
                }
            }
        }
    });
    let (counts, ended): (Vec<_>, Vec<_>) = answers.into_iter().unzip();
    let Some((piece, answer)) = ended.into_iter().flatten().min_by_key(|&(piece, _)| piece) else {
        return Ok(None);
    };
    let in_front = |&&(counted, _): &&(u64, u64)| counted < piece;
    lines += counts
        .iter()
        .flatten()
        .filter(in_front)
        .map(|&(_, count)| count)
        .sum::<u64>();
    Ok(answer?.1.map(|found| Disorder {
        number: lines + found.number,
        ..found
    }))
}

/// `check_piece` checks the lines of the bytes `place` of `file` that end in the bytes `ends`, each
/// against the line in front. The result is the count of the lines, and the first line that `find`
/// names, with the number among the lines of the piece. `buffer` holds the read bytes.
fn check_piece(
    file: &File,
    place: &Range<u64>,
    ends: &Range<u64>,
    terminator: u8,
    buffer: &mut Vec<u8>,
    find: impl Fn(&[u8]) -> Option<usize>,
) -> io::Result<(u64, Option<Disorder>)> {
    let most = ends.start - place.start;
    let mut in_front = BYTES_IN_FRONT.min(most);
    loop {
        let from = ends.start - in_front;
        let (behind, wanted) = (in_front as usize, (ends.end - from) as usize);
        // The last byte is the terminator of an open last line.
        buffer.resize(wanted + 1, 0);
        let mut filled = read_at(file, &mut buffer[..wanted], from)?;
        if filled <= behind {
            return Ok((0, None));
        }
        let ended = filled < wanted || ends.end == place.end;
        if ended && buffer[filled - 1] != terminator {
            buffer[filled] = terminator;
            filled += 1;
        }
        let Some(last) = memchr::memrchr(terminator, &buffer[behind..filled]) else {
            return Ok((0, None));
        };
        // The line in front ends at the last terminator in front of the piece, and starts behind
        // the terminator before.
        let start = memchr::memrchr_iter(terminator, &buffer[..behind]).nth(1);
        if start.is_none() && in_front < most {
            in_front = (4 * in_front).min(most);
            continue;
        }
        let start = start.map_or(0, |end| end + 1);
        let text = &buffer[start..=behind + last];
        let lines_to = |end: usize| {
            let lines = buffer.get(behind..end).unwrap_or_default();
            memchr::memchr_iter(terminator, lines).count() as u64
        };
        let Some(found) = find(text) else {
            return Ok((lines_to(filled), None));
        };
        let line = lines::first_line(&text[found..], terminator);
        let disorder = Disorder {
            number: lines_to(start + found) + 1,
            line: line.unwrap_or_default().to_vec(),
        };
        return Ok((0, Some(disorder)));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use snelsort_testkit::Folder;

    use super::*;
    use crate::strsort::lines;

    /// `with_file` calls `test` with a file that holds `text`.
    fn with_file<Answer>(name: &str, text: &[u8], test: impl FnOnce(&File) -> Answer) -> Answer {
        let folder = Folder::new(&std::env::temp_dir(), &format!("strsort-{name}"));
        let path = folder.path().join("text");
        fs::write(&path, text).unwrap();
        test(&File::open(&path).unwrap())
    }

    /// `numbered` returns `count` ascending lines. The line with the number `at * 1000 + 7` has
    /// `length` bytes more.
    fn numbered(count: usize, length: usize) -> Vec<u8> {
        let mut text = Vec::new();
        for number in 0..count {
            let length = if number % 1_000 == 7 {
                length
            } else {
                number * 13 % 60
            };
            text.extend(format!("{number:08}{}\n", "x".repeat(length)).into_bytes());
        }
        text
    }

    /// `repeated` is the `find` of a check with `-u`.
    fn repeated(text: &[u8]) -> Option<usize> {
        lines::adjacent_disorder(text, b'\n', |before, line| before >= line)
    }

    #[test]
    fn the_check_of_a_file_answers_the_check_of_a_reader() {
        let piece = CHECKED_PIECE as usize;
        let long = numbered(9_000, 3 * piece);
        let short = numbered(40_000, 5_000);
        let longest =
            |last: &[u8]| [&b"a"[..], b"b", b"c", last].map(|line| line.repeat(3 * piece));
        let mut texts = vec![
            Vec::new(),
            b"\n".to_vec(),
            b"b\na".to_vec(),
            vec![b'x'; 3 * piece],
            [vec![b'x'; 3 * piece], b"\nx".to_vec()].concat(),
            [long.clone(), b"0".to_vec()].concat(),
            [short.clone(), b"0\n0\n".to_vec()].concat(),
            longest(b"d").join(&b'\n'),
            longest(b"b").join(&b'\n'),
        ];
        // One changed line at places near the edges of the pieces.
        for edge in [piece, 2 * piece, 5 * piece] {
            for near in [edge - 80, edge - 1, edge, edge + 80] {
                let at = short[..near]
                    .iter()
                    .rposition(|&byte| byte == b'\n')
                    .unwrap()
                    + 1;
                let mut text = short.clone();
                text[at] = b' ';
                texts.push(text);
            }
        }
        texts.extend([long, short]);
        for (number, text) in texts.iter().enumerate() {
            let wanted = lines::first_disorder(&text[..], b'\n', repeated).unwrap();
            // The file has bytes in front of the checked place.
            let whole = [b"zz\nzz", &text[..]].concat();
            let place = 5..whole.len() as u64;
            for threads in [1, 2, 7] {
                let found = with_file("check", &whole, |file| {
                    first_disorder(file, &place, b'\n', threads, repeated).unwrap()
                });
                assert_eq!(found, wanted, "text {number}, {threads} threads");
            }
        }
    }

    #[test]
    fn the_first_of_two_lines_out_of_order_is_the_answer_on_every_thread() {
        let mut text = numbered(100_000, 0);
        let line = |text: &[u8], near: usize| {
            text[..near]
                .iter()
                .rposition(|&byte| byte == b'\n')
                .unwrap()
                + 1
        };
        let first = line(&text, text.len() / 2);
        let last = line(&text, text.len() / 2 + 2 * CHECKED_PIECE as usize);
        (text[first], text[last]) = (b' ', b' ');
        let number = text[..first].iter().filter(|&&byte| byte == b'\n').count() + 1;
        with_file("two", &text, |file| {
            for _ in 0..50 {
                let place = 0..text.len() as u64;
                let found = first_disorder(file, &place, b'\n', 8, repeated).unwrap();
                assert_eq!(found.unwrap().number, number as u64);
            }
        });
    }

    #[test]
    fn a_read_on_threads_returns_the_bytes_of_the_file() {
        let text = numbered(100_000, 9_000);
        with_file("read", &text, |file| {
            for threads in [1, 3, 8] {
                let bytes = |from: usize, to: usize| {
                    read(file, &(from as u64..to as u64), threads).unwrap()
                };
                assert!(bytes(0, text.len()) == text);
                assert!(bytes(11, text.len()) == text[11..]);
                // A size from before another program cut the file.
                assert!(bytes(11, text.len() + 5 * BYTES_PER_THREAD) == text[11..]);
                assert_eq!(bytes(2, 5), text[2..5]);
                assert_eq!(bytes(2, 2), b"");
            }
        });
    }
}
