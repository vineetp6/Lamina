//! Lazy tile decode on a worker pool (Requirement 9.2). A tile is decoded the first time it is
//! requested, which happens when it first becomes visible.

use crate::pyramid::TileKey;
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Produces the pixels of one tile. Implementations decode from the blob store or scratch cache.
pub trait TileDecoder: Send + Sync + 'static {
    type Tile: Send + 'static;
    fn decode(&self, key: TileKey) -> Result<Self::Tile, String>;
}

type Job = TileKey;

/// Worker pool that decodes requested tiles in the background.
pub struct TileLoader<D: TileDecoder> {
    jobs: Option<Sender<Job>>,
    results: Receiver<(TileKey, Result<D::Tile, String>)>,
    pending: HashSet<TileKey>,
    workers: Vec<JoinHandle<()>>,
}

impl<D: TileDecoder> TileLoader<D> {
    pub fn new(decoder: D, threads: usize) -> Self {
        let decoder = Arc::new(decoder);
        let (jobs_tx, jobs_rx) = channel::<Job>();
        let jobs_rx = Arc::new(Mutex::new(jobs_rx));
        let (res_tx, results) = channel();
        let workers = (0..threads.max(1))
            .map(|_| {
                let rx = Arc::clone(&jobs_rx);
                let tx = res_tx.clone();
                let dec = Arc::clone(&decoder);
                std::thread::spawn(move || loop {
                    let job = match rx.lock() {
                        Ok(g) => g.recv(),
                        Err(_) => return,
                    };
                    let Ok(key) = job else { return };
                    if tx.send((key, dec.decode(key))).is_err() {
                        return;
                    }
                })
            })
            .collect();
        Self { jobs: Some(jobs_tx), results, pending: HashSet::new(), workers }
    }

    /// Queues a decode unless the tile is already in flight. Returns whether a job was queued.
    pub fn request(&mut self, key: TileKey) -> bool {
        if !self.pending.insert(key) {
            return false;
        }
        match &self.jobs {
            Some(tx) if tx.send(key).is_ok() => true,
            _ => {
                self.pending.remove(&key);
                false
            }
        }
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Collects every decode finished so far without blocking.
    pub fn poll(&mut self) -> Vec<(TileKey, Result<D::Tile, String>)> {
        let done: Vec<_> = self.results.try_iter().collect();
        for (k, _) in &done {
            self.pending.remove(k);
        }
        done
    }

    /// Blocks until `n` results arrive (or the workers are gone). Intended for tests and shutdown.
    pub fn wait(&mut self, n: usize) -> Vec<(TileKey, Result<D::Tile, String>)> {
        let mut out = Vec::new();
        while out.len() < n {
            match self.results.recv() {
                Ok(r) => {
                    self.pending.remove(&r.0);
                    out.push(r);
                }
                Err(_) => break,
            }
        }
        out
    }
}

impl<D: TileDecoder> Drop for TileLoader<D> {
    fn drop(&mut self) {
        self.jobs.take();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counting(Arc<AtomicUsize>);
    impl TileDecoder for Counting {
        type Tile = u32;
        fn decode(&self, key: TileKey) -> Result<u32, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            if key.x == 99 {
                Err("bad".into())
            } else {
                Ok(key.x + key.y)
            }
        }
    }

    fn k(x: u32, y: u32) -> TileKey {
        TileKey { level: 0, x, y }
    }

    #[test]
    fn decodes_lazily_once_per_in_flight_tile() {
        let n = Arc::new(AtomicUsize::new(0));
        let mut l = TileLoader::new(Counting(n.clone()), 2);
        assert_eq!(n.load(Ordering::SeqCst), 0); // nothing decoded until requested
        assert!(l.request(k(1, 2)));
        assert!(!l.request(k(1, 2)));
        l.request(k(99, 0));
        let mut r = l.wait(2);
        r.sort_by_key(|(key, _)| key.x);
        assert_eq!(r[0].1, Ok(3));
        assert!(r[1].1.is_err());
        assert_eq!(n.load(Ordering::SeqCst), 2);
        assert_eq!(l.pending(), 0);
        assert!(l.poll().is_empty());
    }
}
