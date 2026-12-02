//! Background chunk generation and meshing on worker threads.
//!
//! The game thread asks for work (`request_*`) and collects finished results every frame
//! (`poll`). Workers only ever see immutable snapshots (`Arc` chunks, the shared terrain
//! generator), so the game never waits for them and never sees half-built data.

use std::collections::{HashMap, HashSet};
use std::sync::{
    mpsc::{channel, Receiver, Sender},
    Arc, Mutex,
};
use std::thread;

use crate::blocks::{AtlasInfo, Registry};
use crate::mesh::{self, MeshData};
use crate::terrain::Terrain;
use crate::world::{Cell, Chunk, ChunkKey, NeighborView};

enum Job {
    Gen { key: ChunkKey, edits: Option<HashMap<u32, Cell>> },
    Mesh { view: NeighborView },
}

pub enum Done {
    Gen { key: ChunkKey, chunk: Chunk },
    /// `version` is the chunk version the mesh was built from; stale meshes are dropped.
    Mesh { key: ChunkKey, version: u64, mesh: MeshData },
}

pub struct ChunkLoader {
    jobs: Option<Sender<Job>>,
    results: Receiver<Done>,
    pending_gen: HashSet<ChunkKey>,
    pending_mesh: HashSet<ChunkKey>,
    threads: usize,
}

/// One core stays free for the game thread.
pub fn default_threads() -> usize {
    thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).clamp(1, 4)
}

impl ChunkLoader {
    pub fn new(terrain: Arc<Terrain>, registry: Arc<Registry>, atlas: AtlasInfo, threads: usize) -> ChunkLoader {
        let (job_tx, job_rx) = channel::<Job>();
        let (done_tx, done_rx) = channel::<Done>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let threads = threads.max(1);
        for n in 0..threads {
            let (job_rx, done_tx) = (job_rx.clone(), done_tx.clone());
            let (terrain, registry) = (terrain.clone(), registry.clone());
            let spawned = thread::Builder::new().name(format!("chunk-worker-{n}")).spawn(move || loop {
                // hold the lock only while waiting for a job, not while working
                let job = match job_rx.lock() {
                    Ok(rx) => rx.recv(),
                    Err(_) => return,
                };
                let Ok(job) = job else { return }; // the game dropped the loader: stop
                let done = match job {
                    Job::Gen { key, edits } => {
                        Done::Gen { key, chunk: terrain.generate(key, edits.as_ref(), registry.blocks.len()) }
                    }
                    Job::Mesh { view } => {
                        let (key, version) = (view.key, view.center.version);
                        Done::Mesh { key, version, mesh: mesh::build_view(&view, &registry, &atlas, 0) }
                    }
                };
                if done_tx.send(done).is_err() {
                    return;
                }
            });
            if let Err(e) = spawned {
                log_error!("cannot start a chunk worker thread: {e}");
            }
        }
        ChunkLoader { jobs: Some(job_tx), results: done_rx, pending_gen: HashSet::new(), pending_mesh: HashSet::new(), threads }
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    /// (generation jobs, mesh jobs) that were sent and have not come back yet.
    pub fn in_flight(&self) -> (usize, usize) {
        (self.pending_gen.len(), self.pending_mesh.len())
    }

    pub fn is_pending_gen(&self, key: ChunkKey) -> bool {
        self.pending_gen.contains(&key)
    }

    pub fn is_pending_mesh(&self, key: ChunkKey) -> bool {
        self.pending_mesh.contains(&key)
    }

    /// Returns false if this chunk is already being generated.
    pub fn request_gen(&mut self, key: ChunkKey, edits: Option<HashMap<u32, Cell>>) -> bool {
        if !self.pending_gen.insert(key) {
            return false;
        }
        self.send(Job::Gen { key, edits });
        true
    }

    /// Returns false if this chunk is already being meshed.
    pub fn request_mesh(&mut self, view: NeighborView) -> bool {
        if !self.pending_mesh.insert(view.key) {
            return false;
        }
        self.send(Job::Mesh { view });
        true
    }

    fn send(&self, job: Job) {
        if let Some(tx) = &self.jobs {
            let _ = tx.send(job);
        }
    }

    /// Finished work, at most `max` items (the rest stays queued for the next frame).
    pub fn poll(&mut self, max: usize) -> Vec<Done> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.results.try_recv() {
                Ok(d) => {
                    match &d {
                        Done::Gen { key, .. } => self.pending_gen.remove(key),
                        Done::Mesh { key, .. } => self.pending_mesh.remove(key),
                    };
                    out.push(d);
                }
                Err(_) => break,
            }
        }
        out
    }
}

impl Drop for ChunkLoader {
    fn drop(&mut self) {
        self.jobs = None; // workers see the closed channel and exit
    }
}
