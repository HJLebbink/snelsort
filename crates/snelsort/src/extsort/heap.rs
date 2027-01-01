//! The heap of the cursors of a merge, and the write of the merged lines.
//!
//! The heap holds the cursors with a line, the least line on top. A line of an earlier input
//! wins an equal compare, as `FileComparator` of `src/merge.rs` of `uu_sort` 0.10.0 (commit
//! 28b6856d, MIT license).

use std::cmp::Ordering;
use std::io::{self, Write};

use crate::extsort::cursor::Cursor;
use crate::extsort::{Error, Format, Merging};

/// The numbers of the cursors with a line, the least line on top.
struct Heap {
    cursors: Vec<u32>,
}

impl Heap {
    /// `new` returns the heap of the cursors of `cursors` that are not done.
    fn new<C: Cursor, Cmp: Fn(&[u8], &[u8]) -> Ordering>(cursors: &[C], compare: &Cmp) -> Heap {
        let with_a_line =
            (0..cursors.len() as u32).filter(|&index| !cursors[index as usize].done());
        let mut heap = Heap {
            cursors: with_a_line.collect(),
        };
        for start in (0..heap.cursors.len() / 2).rev() {
            heap.sift_down(start, cursors, compare);
        }
        heap
    }

    /// `sift_down` moves the cursor at `start` down to the place of the line. The merge calls
    /// `sift_down` once for each written line.
    #[inline(always)]
    fn sift_down<C: Cursor, Cmp: Fn(&[u8], &[u8]) -> Ordering>(
        &mut self,
        start: usize,
        cursors: &[C],
        compare: &Cmp,
    ) {
        let moved = self.cursors[start];
        let mut held = start;
        let mut child = 2 * held + 1;
        while child < self.cursors.len() {
            let other = child + 1;
            if other < self.cursors.len()
                && self.less(cursors, self.cursors[other], self.cursors[child], compare)
            {
                child = other;
            }
            if !self.less(cursors, self.cursors[child], moved, compare) {
                break;
            }
            self.cursors[held] = self.cursors[child];
            held = child;
            child = 2 * held + 1;
        }
        self.cursors[held] = moved;
    }

    /// `sift_to_bottom` moves the cursor on top down along the lesser children to a place without
    /// a child, and then up to the place of the line, as the pop of `binary_heap_plus`, the heap of
    /// the reference. [`Heap::sift_down`] asks other pairs, and under an order that is not
    /// transitive, the pairs decide the next cursor on top.
    fn sift_to_bottom<C: Cursor, Cmp: Fn(&[u8], &[u8]) -> Ordering>(
        &mut self,
        cursors: &[C],
        compare: &Cmp,
    ) {
        let moved = self.cursors[0];
        let mut held = 0;
        let mut child = 1;
        while child < self.cursors.len() {
            let other = child + 1;
            if other < self.cursors.len()
                && self.less(cursors, self.cursors[other], self.cursors[child], compare)
            {
                child = other;
            }
            self.cursors[held] = self.cursors[child];
            held = child;
            child = 2 * held + 1;
        }
        while held > 0 {
            let parent = (held - 1) / 2;
            if !self.less(cursors, moved, self.cursors[parent], compare) {
                break;
            }
            self.cursors[held] = self.cursors[parent];
            held = parent;
        }
        self.cursors[held] = moved;
    }

    /// `less` tells whether the line of the cursor `left` comes in front of the line of the
    /// cursor `right`. No function of a merge runs more often.
    #[inline(always)]
    fn less<C: Cursor, Cmp: Fn(&[u8], &[u8]) -> Ordering>(
        &self,
        cursors: &[C],
        left: u32,
        right: u32,
        compare: &Cmp,
    ) -> bool {
        let (one, two) = (
            cursors[left as usize].ordered(),
            cursors[right as usize].ordered(),
        );
        match compare(one, two) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => left < right,
        }
    }

    /// `drop_top` takes the cursor on top out of the heap.
    #[inline]
    fn drop_top<C: Cursor, Cmp: Fn(&[u8], &[u8]) -> Ordering>(
        &mut self,
        cursors: &[C],
        compare: &Cmp,
    ) {
        let last = self.cursors.pop().expect("a cursor on top");
        if !self.cursors.is_empty() {
            self.cursors[0] = last;
            self.sift_to_bottom(cursors, compare);
        }
    }
}

/// `write_merged` writes the lines of `cursors` to `sink` in the order of `merging`. A line goes to
/// the sink from the bytes of the cursor, with the terminator, or through `print`.
///
/// With `format.unique`, the merge drops a line that compares equal to the line taken last, written
/// or not, as `write_next` of `merge.rs` of the reference. Under an order that is not transitive,
/// the line written last can answer otherwise: of three lines, the first can equal the second and
/// the second the third, while the first and the third differ. `before` holds the compared bytes of
/// the line taken last, at the start and at the end of the merge.
///
/// A cursor with a failed read gives no line more. The answer holds the first such failure when
/// every other line is written, as the reader thread of the reference reports a failure at the
/// end of the merge.
///
/// # Errors
///
/// A failed write to `sink`.
pub(crate) fn write_merged<C: Cursor, Cmp>(
    cursors: &mut [C],
    merging: &Merging<'_, Cmp>,
    before: &mut Option<Vec<u8>>,
    sink: &mut impl Write,
) -> io::Result<Option<Error>>
where
    Cmp: Fn(&[u8], &[u8]) -> Ordering,
{
    let Merging {
        format: Format { unique, .. },
        compare,
        print,
        ..
    } = merging;
    let mut heap = Heap::new(cursors, compare);
    let mut failed: Option<Error> = None;
    while let Some(&least) = heap.cursors.first() {
        let least = least as usize;
        let ordered = cursors[least].ordered();
        let equals = |before: &Vec<u8>| compare(before, ordered) == Ordering::Equal;
        let repeat = before.as_ref().is_some_and(equals);
        if !repeat {
            match print {
                Some(print) => print(sink, cursors[least].current())?,
                None => sink.write_all(cursors[least].written())?,
            }
        }
        if *unique {
            let ordered = cursors[least].ordered();
            ordered.clone_into(before.get_or_insert_default());
        }
        if let Err(error) = cursors[least].advance() {
            failed = failed.or(Some(error));
            // The merge goes on without the lines of the cursor, as the reference loses the bytes
            // of such an input.
            cursors[least].cap(0);
        }
        if cursors[least].done() {
            heap.drop_top(cursors, compare);
        } else {
            heap.sift_down(0, cursors, compare);
        }
    }
    Ok(failed)
}
