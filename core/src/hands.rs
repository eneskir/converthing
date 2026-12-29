//! Work on several threads.

use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// What takes no longer than this is done by one hand: calling others takes longer when the computer is busy.
const ALONE: Duration = Duration::from_millis(1);
/// Each hand comes for so many pieces, so that none waits long for a slow one.
const TURNS: usize = 4;

/// Hands of the whole program that help somebody, given back at the end.
/// Files that are converted at the same time, and work inside of work, share them.
struct Helpers(usize);

impl Helpers {
    fn free() -> &'static AtomicUsize {
        const HANDS: usize = 8;
        static FREE: OnceLock<AtomicUsize> = OnceLock::new();
        FREE.get_or_init(|| AtomicUsize::new(thread::available_parallelism().map_or(1, usize::from).min(HANDS) - 1))
    }

    /// At most as many as there is use for beside the one who asks.
    fn call(most: usize) -> Self {
        let mut got = 0;
        let take = |free: usize| {
            got = free.min(most);
            Some(free - got)
        };
        // It always has an answer.
        let _ = Self::free().fetch_update(Ordering::Relaxed, Ordering::Relaxed, take);
        Self(got)
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        Self::free().fetch_add(self.0, Ordering::Relaxed);
    }
}

/// `work` by the one who asks and by all who help.
fn together<T: Send>(helpers: &Helpers, work: impl Fn() -> T + Sync) -> Vec<T> {
    thread::scope(|scope| {
        let others: Vec<_> = (0..helpers.0).map(|_| scope.spawn(&work)).collect();
        let mut done = vec![work()];
        done.extend(others.into_iter().map(|other| other.join().expect("it only counts")));
        done
    })
}

/// `make` for every number, on several threads.
pub fn beside<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let begin = Instant::now();
    let mut made = Vec::with_capacity(count);
    while made.len() < count && begin.elapsed() < ALONE {
        made.push(make(made.len()));
    }
    if made.len() == count {
        return made;
    }
    let helpers = Helpers::call(count - made.len() - 1);
    let share = (count - made.len()).div_ceil((helpers.0 + 1) * TURNS);
    let next = AtomicUsize::new(made.len());
    let mut pieces: Vec<(usize, Vec<T>)> = together(&helpers, || {
        let mut own = Vec::new();
        loop {
            let from = next.fetch_add(share, Ordering::Relaxed);
            if from >= count {
                return own;
            }
            own.push((from, (from..(from + share).min(count)).map(&make).collect()));
        }
    })
    .into_iter()
    .flatten()
    .collect();
    pieces.sort_by_key(|(from, _)| *from);
    made.extend(pieces.into_iter().flat_map(|(_, piece)| piece));
    made
}

/// Fills `data` in pieces of this length, on several threads.
pub fn fill<T: Send>(data: &mut [T], length: usize, make: impl Fn(usize, &mut [T]) + Sync) {
    let length = length.max(1);
    let (begin, mut first, mut data) = (Instant::now(), 0, data);
    while !data.is_empty() && begin.elapsed() < ALONE {
        let end = length.min(data.len());
        let (piece, rest) = mem::take(&mut data).split_at_mut(end);
        make(first, piece);
        (first, data) = (first + 1, rest);
    }
    let count = data.len().div_ceil(length);
    if count == 0 {
        return;
    }
    let helpers = Helpers::call(count - 1);
    let share = count.div_ceil((helpers.0 + 1) * TURNS);
    let parts = Mutex::new(data.chunks_mut(share * length).enumerate());
    let take = || parts.lock().unwrap_or_else(PoisonError::into_inner).next();
    together(&helpers, || {
        while let Some((at, part)) = take() {
            for (piece, dots) in part.chunks_mut(length).enumerate() {
                make(first + at * share + piece, dots);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_hands_keep_the_order() {
        assert_eq!(beside(100, |number| number * 2), (0..100).map(|number| number * 2).collect::<Vec<_>>());
        assert!(beside(0, |number| number).is_empty());
        let mut data = [0; 50];
        fill(&mut data, 4, |number, piece| piece.fill(number as u8));
        assert!(data.iter().enumerate().all(|(at, value)| usize::from(*value) == at / 4));
        fill(&mut [0; 0], 0, |_, _| unreachable!());
    }

    #[test]
    fn work_inside_of_work_never_calls_more_hands_than_there_are() {
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let sums = beside(40, |one| {
            beside(20, |other| {
                most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                thread::sleep(Duration::from_micros(300));
                now.fetch_sub(1, Ordering::SeqCst);
                one * other
            })
        });
        assert!(sums.iter().enumerate().all(|(one, all)| *all == (0..20).map(|other| one * other).collect::<Vec<_>>()));
        assert!(most.into_inner() <= 8);
    }
}
