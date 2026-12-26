//! Work on a list spread over a few threads, its results taken in the list's order.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError, mpsc};

use crate::source::Source;

/// Most threads used: more only wait for the memory.
const MAX_WORKERS: usize = 8;

/// Calls `take` with a function that gives `work(src, &items[0])`, `work(src, &items[1])`, ...
/// and `None` after the last. No more than a few results are made before they are asked for, and
/// none if threads may not share `src`.
pub(super) fn in_order<T: Sync, R: Send, O>(
    src: &(impl Source + ?Sized),
    items: &[T],
    work: impl Fn(&dyn Source, &T) -> R + Sync,
    take: impl FnOnce(&mut dyn FnMut() -> Option<R>) -> O,
) -> O {
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_WORKERS)
        .min(items.len());
    let mut items = items.iter();
    let Some(src) = src.shared().filter(|_| workers > 1) else {
        return take(&mut || items.next().map(|item| work(&src, item)));
    };
    // Each item goes to a worker with the way back for its result.
    let (jobs, queue) = mpsc::channel::<(&T, mpsc::Sender<R>)>();
    let queue = Mutex::new(queue);
    let (queue, work) = (&queue, &work);
    std::thread::scope(|scope| {
        // Dropped here, which sends the workers home.
        let jobs = jobs;
        for _ in 0..workers {
            scope.spawn(move || {
                loop {
                    let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok((item, result)) = job else {
                        return;
                    };
                    // Nobody waits for it when `take` ended early.
                    let _ = result.send(work(src, item));
                }
            });
        }
        let mut waiting = VecDeque::new();
        take(&mut || {
            while waiting.len() < workers + 2 {
                let Some(item) = items.next() else {
                    break;
                };
                let (result, made) = mpsc::channel();
                waiting.push_back((item, made));
                // The workers outlive this, and an item they lose is made below.
                let _ = jobs.send((item, result));
            }
            let (item, made) = waiting.pop_front()?;
            // A worker that panicked sends nothing: the panic then happens here, as it would
            // without the threads.
            Some(made.recv().unwrap_or_else(|_| work(src, item)))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Error, Result};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Files {
        shared: bool,
    }

    impl Source for Files {
        fn size(&self, path: &str) -> Result<u64> {
            Err(Error::NotFound(path.to_owned()))
        }

        fn read_at(&self, path: &str, _: u64, _: usize) -> Result<Vec<u8>> {
            Err(Error::NotFound(path.to_owned()))
        }

        fn shared(&self) -> Option<&(dyn Source + Sync)> {
            self.shared.then_some(self)
        }
    }

    #[test]
    fn results_come_in_the_order_of_the_items_and_not_far_ahead() {
        let items: Vec<usize> = (0..200).collect();
        let made = AtomicUsize::new(0);
        let work = |_: &dyn Source, &i: &usize| {
            // Later items of a few are done sooner.
            std::thread::sleep(std::time::Duration::from_micros((7 - i as u64 % 8) * 100));
            made.fetch_add(1, Ordering::Relaxed);
            i * 2
        };
        let taken = in_order(&Files { shared: true }, &items, work, |next| {
            let mut taken = Vec::new();
            while let Some(result) = next() {
                taken.push(result);
                assert!(made.load(Ordering::Relaxed) <= taken.len() + MAX_WORKERS + 2);
            }
            taken
        });
        assert_eq!(taken, items.iter().map(|i| i * 2).collect::<Vec<_>>());
    }

    #[test]
    fn taking_only_some_results_ends() {
        let items: Vec<usize> = (0..200).collect();
        for shared in [true, false] {
            let files = Files { shared };
            let first = in_order(&files, &items, |_, &i| i, |next| [next(), next()]);
            assert_eq!(first, [Some(0), Some(1)]);
            assert_eq!(
                in_order(&files, &items[..0], |_, &i| i, |next| next()),
                None
            );
        }
    }
}
