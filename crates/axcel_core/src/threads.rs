//! Work on parts of something large on several threads.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many threads share large work: one per processor up to eight, or
/// what `AXCEL_CALC_THREADS` says (1 turns the threads off).
pub fn thread_count() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| {
        std::env::var("AXCEL_CALC_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(8)))
            .max(1)
    })
}

/// Runs `work` on each part of `items`, `chunk` at a time, on up to
/// `threads` threads, and gives what it makes of each in their order.
pub fn in_parts<T: Sync, U: Send>(
    items: &[T],
    chunk: usize,
    threads: usize,
    work: impl Fn(&[T]) -> U + Sync,
) -> Vec<U> {
    let threads = threads.min(items.len().div_ceil(chunk));
    if threads < 2 {
        return items.chunks(chunk).map(work).collect();
    }
    // Threads take the next chunk that nobody has, so a chunk of slow
    // work does not leave the other threads idle.
    let next = AtomicUsize::new(0);
    let run = || {
        let mut out = Vec::new();
        loop {
            let start = next.fetch_add(chunk, Ordering::Relaxed);
            if start >= items.len() {
                return out;
            }
            let end = (start + chunk).min(items.len());
            out.push((start, work(&items[start..end])));
        }
    };
    let mut parts = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(run)).collect();
        let mut parts = run();
        for other in others {
            match other.join() {
                Ok(done) => parts.extend(done),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        parts
    });
    parts.sort_unstable_by_key(|(start, _)| *start);
    parts.into_iter().map(|(_, part)| part).collect()
}

/// Joins what [`in_parts`] made of each part.
pub fn joined<T>(parts: Vec<Vec<T>>) -> Vec<T> {
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    for mut part in parts {
        out.append(&mut part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_come_back_in_order() {
        let items: Vec<u32> = (0..1000).collect();
        for threads in [1, 3, 64] {
            let parts = in_parts(&items, 7, threads, |part| {
                part.iter().map(|n| n * 2).collect::<Vec<_>>()
            });
            assert_eq!(parts.len(), 143);
            assert!(joined(parts).into_iter().eq((0..1000).map(|n| n * 2)));
        }
        assert!(in_parts(&[] as &[u8], 7, 4, <[u8]>::len).is_empty());
    }
}
