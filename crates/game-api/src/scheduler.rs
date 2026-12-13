//! Moving work onto the game thread.
//!
//! Game memory and engine functions are touched only on the game thread, from a once-a-frame
//! hook. Other threads (network, scripting) never call the game: they [`GameThreadQueue::post`]
//! a job, and the hook calls [`GameThreadQueue::run`] with a time budget, so a burst of work
//! spreads over frames instead of stalling one. The queue is bounded: when it is full, `post`
//! refuses rather than letting memory grow while the game thread is stalled (loading screens).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub type Job<G> = Box<dyn FnOnce(&mut G) + Send>;

/// The queue is full; the job was not accepted.
#[derive(Debug, PartialEq, Eq)]
pub struct QueueFull;

pub struct GameThreadQueue<G> {
    jobs: Mutex<VecDeque<Job<G>>>,
    capacity: usize,
}

/// What one [`GameThreadQueue::run`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RunReport {
    pub ran: usize,
    pub left: usize,
}

impl<G> GameThreadQueue<G> {
    pub fn new(capacity: usize) -> Self {
        Self { jobs: Mutex::new(VecDeque::new()), capacity }
    }

    /// From any thread. Never blocks on the game thread's work (jobs run outside the lock).
    pub fn post(&self, job: Job<G>) -> Result<(), QueueFull> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.len() >= self.capacity {
            return Err(QueueFull);
        }
        jobs.push_back(job);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// On the game thread: runs jobs in order until the queue is empty or `budget` is spent.
    /// At least one job runs per call, so the queue always makes progress.
    pub fn run(&self, game: &mut G, budget: Duration) -> RunReport {
        let start = Instant::now();
        let mut ran = 0;
        loop {
            let job = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            let Some(job) = job else { break };
            job(game);
            ran += 1;
            if start.elapsed() >= budget {
                break;
            }
        }
        RunReport { ran, left: self.len() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn runs_in_order_bounded_and_budgeted() {
        let q: GameThreadQueue<Vec<u32>> = GameThreadQueue::new(3);
        for i in 0..3 {
            q.post(Box::new(move |g: &mut Vec<u32>| g.push(i))).unwrap();
        }
        assert_eq!(q.post(Box::new(|_| {})), Err(QueueFull));
        let mut game = Vec::new();
        let r = q.run(&mut game, Duration::ZERO);
        assert_eq!(r, RunReport { ran: 1, left: 2 }, "zero budget still runs one job");
        let r = q.run(&mut game, Duration::from_secs(1));
        assert_eq!(r, RunReport { ran: 2, left: 0 });
        assert_eq!(game, vec![0, 1, 2]);
    }

    #[test]
    fn post_from_other_threads() {
        let q: Arc<GameThreadQueue<u32>> = Arc::new(GameThreadQueue::new(1000));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let q = q.clone();
                std::thread::spawn(move || {
                    for _ in 0..100 {
                        q.post(Box::new(|g: &mut u32| *g += 1)).unwrap();
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        let mut n = 0;
        q.run(&mut n, Duration::from_secs(5));
        assert_eq!(n, 400);
    }
}
