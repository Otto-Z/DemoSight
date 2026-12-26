use crate::cache::{AnalysisSource, run_with_cache_with_observer};
use crate::config::AnalysisConfig;
use crate::model::AnalysisResult;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisProgress {
    pub stage: String,
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone)]
pub struct AnalysisRunResult {
    pub result: Result<AnalysisResult, AnalysisRunError>,
    pub cache_status: crate::cache::AnalysisCacheStatus,
    pub compute_count: u32,
    pub rays_cast: u64,
    pub write_ms: u128,
    pub total_ms: u128,
    pub worker_thread: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisRunError {
    Cancelled,
    Failed(String),
}

pub struct AnalysisJob {
    pub progress_rx: Receiver<AnalysisProgress>,
    pub result_rx: Receiver<AnalysisRunResult>,
    pub cancel: Arc<AtomicBool>,
    pub join_handle: std::thread::JoinHandle<()>,
}

impl AnalysisJob {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[cfg(windows)]
pub(crate) fn lower_current_thread_priority() {
    const THREAD_PRIORITY_LOWEST: i32 = -2;
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
    }
    // Best-effort: lowering priority on our own background worker never affects correctness.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(not(windows))]
pub(crate) fn lower_current_thread_priority() {}

/// Spawn analysis on a dedicated worker. The calling thread only constructs
/// channels, clones the owned source, spawns, and returns immediately.
pub fn spawn_analysis(source: AnalysisSource, config: AnalysisConfig) -> AnalysisJob {
    let (progress_tx, progress_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let join_handle = std::thread::Builder::new()
        .name("demosight-analysis-worker".into())
        .spawn(move || {
            lower_current_thread_priority();
            let worker_thread = std::thread::current().name().map(str::to_string);
            send_progress(&progress_tx, "started", 0, 1);
            if worker_cancel.load(Ordering::Relaxed) {
                let _ = result_tx.send(cancelled_result(worker_thread));
                return;
            }
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_worker(source, config, &progress_tx, &worker_cancel)
            }));
            let result = match outcome {
                Ok(Ok((result, status, compute_count, rays, write_ms, total_ms, thread))) => {
                    AnalysisRunResult {
                        result: Ok(result),
                        cache_status: status,
                        compute_count,
                        rays_cast: rays,
                        write_ms,
                        total_ms,
                        worker_thread: Some(thread),
                    }
                }
                Ok(Err(error)) => AnalysisRunResult {
                    result: Err(error),
                    cache_status: crate::cache::AnalysisCacheStatus::Disabled,
                    compute_count: 0,
                    rays_cast: 0,
                    write_ms: 0,
                    total_ms: 0,
                    worker_thread,
                },
                Err(payload) => AnalysisRunResult {
                    result: Err(AnalysisRunError::Failed(format!(
                        "worker panic: {payload:?}"
                    ))),
                    cache_status: crate::cache::AnalysisCacheStatus::Disabled,
                    compute_count: 0,
                    rays_cast: 0,
                    write_ms: 0,
                    total_ms: 0,
                    worker_thread,
                },
            };
            let _ = result_tx.send(result);
        })
        .expect("spawn demosight-analysis worker");
    AnalysisJob {
        progress_rx,
        result_rx,
        cancel,
        join_handle,
    }
}

fn cancelled_result(worker_thread: Option<String>) -> AnalysisRunResult {
    AnalysisRunResult {
        result: Err(AnalysisRunError::Cancelled),
        cache_status: crate::cache::AnalysisCacheStatus::Disabled,
        compute_count: 0,
        rays_cast: 0,
        write_ms: 0,
        total_ms: 0,
        worker_thread,
    }
}

fn send_progress(tx: &Sender<AnalysisProgress>, stage: &str, done: usize, total: usize) {
    let _ = tx.send(AnalysisProgress {
        stage: stage.into(),
        done,
        total,
    });
}

type WorkerOutcome = (
    AnalysisResult,
    crate::cache::AnalysisCacheStatus,
    u32,
    u64,
    u128,
    u128,
    String,
);
fn run_worker(
    source: AnalysisSource,
    config: AnalysisConfig,
    progress_tx: &Sender<AnalysisProgress>,
    cancel: &Arc<AtomicBool>,
) -> Result<WorkerOutcome, AnalysisRunError> {
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let started = std::time::Instant::now();
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalysisRunError::Cancelled);
    }
    // A cache hit must not traverse the ray engine. run_with_cache performs
    // lookup -> hit return; the worker still reports progress around it.
    send_progress(progress_tx, "cache_lookup", 0, 1);
    struct WorkerObserver<'a> {
        tx: &'a Sender<AnalysisProgress>,
        cancel: Arc<AtomicBool>,
    }
    impl crate::engine::AnalysisObserver for WorkerObserver<'_> {
        fn on_stage(&mut self, stage: &str, done: usize, total: usize) {
            send_progress(self.tx, stage, done, total);
        }
        fn cancelled(&self) -> bool {
            self.cancel.load(Ordering::Relaxed)
        }
        fn cancellation_flag(&self) -> Option<Arc<AtomicBool>> {
            Some(Arc::clone(&self.cancel))
        }
    }
    let mut observer = WorkerObserver {
        tx: progress_tx,
        cancel: Arc::clone(cancel),
    };
    let outcome = run_with_cache_with_observer(&source, &config, &mut observer).map_err(|e| {
        if e == "CANCELLED" {
            AnalysisRunError::Cancelled
        } else {
            AnalysisRunError::Failed(e)
        }
    })?;
    if cancel.load(Ordering::Relaxed) && outcome.compute_count > 0 {
        return Err(AnalysisRunError::Cancelled);
    }
    send_progress(progress_tx, "complete", 1, 1);
    let rays = outcome.rays_cast;
    let compute_count = outcome.compute_count;
    Ok((
        outcome.result,
        outcome.status,
        compute_count,
        rays,
        outcome.write_ms,
        started.elapsed().as_millis(),
        thread,
    ))
}
