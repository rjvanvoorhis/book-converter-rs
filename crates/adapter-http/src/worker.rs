//! The job worker: runs the jobs that use the TTS engine or most of the CPU
//! (generating, extending, regenerating, finalizing) one at a time, in the
//! order the server accepted them.
//!
//! Each such job is a whole book's worth of work. Run side by side, they
//! shared the engine's workers, so every book slowed down together and the
//! first finished about when the last did. Two jobs on different engine
//! tiers, or a finalize (one ffmpeg per core) beside a generation, really
//! did overload the machine. Jobs that are quick, or that the UI waits on
//! (extracting, detecting speakers, voice samples, analysis, publishing,
//! updating a book), don't come here; they start at once as before.
//!
//! A job waits in `Queued` until the worker reaches it. One cancelled while
//! waiting is skipped. If one panics, it is marked failed and the worker
//! goes on to the next. The queue lives in memory: on a restart its jobs
//! are lost, and `bin` marks them failed at startup
//! ([`FailInterruptedJobs`]).

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
};

use app::{
    ports::jobs::JobRepository,
    use_cases::job_control::{FailInterruptedJobs, GetJob},
};
use domain::{ids::JobId, job::JobState};
use tokio::sync::mpsc;

use crate::dynports::StoreHandle;

/// One job's work, run to its end.
type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What the job reads when its work panicked.
const CRASHED: &str = "the job crashed; see the server log";

/// Runs submitted jobs one at a time, in submission order. Cloning shares
/// the one queue.
#[derive(Clone)]
pub struct JobWorker<R = StoreHandle> {
    jobs: R,
    /// Started on the first [`submit`](Self::submit), so building the
    /// worker needs no tokio runtime.
    queue: Arc<OnceLock<mpsc::UnboundedSender<(JobId, Work)>>>,
}

impl<R> JobWorker<R>
where
    R: JobRepository + Clone + Send + Sync + 'static,
{
    /// A worker that checks job states in `jobs`.
    #[must_use]
    pub fn new(jobs: R) -> Self {
        Self {
            jobs,
            queue: Arc::new(OnceLock::new()),
        }
    }

    /// Queues `work` for the job `job`, behind everything submitted before
    /// it. `work` is the job's whole run, its `Run*` call included; it runs
    /// only if the job is still `Queued` when its turn comes.
    ///
    /// # Panics
    /// Called outside a tokio runtime, the first time.
    pub fn submit(&self, job: JobId, work: impl Future<Output = ()> + Send + 'static) {
        let queue = self.queue.get_or_init(|| {
            let (sender, receiver) = mpsc::unbounded_channel();
            tokio::spawn(drain(self.jobs.clone(), receiver));
            sender
        });
        // The receiver lives as long as the worker task, which never ends
        // while a sender exists, so this can't fail.
        if queue.send((job, Box::pin(work))).is_err() {
            eprintln!("job worker stopped; job {job} will not run");
        }
    }
}

/// The worker task: each job in turn, to its end.
async fn drain<R>(jobs: R, mut queue: mpsc::UnboundedReceiver<(JobId, Work)>)
where
    R: JobRepository + Clone + Send + Sync + 'static,
{
    while let Some((job, work)) = queue.recv().await {
        match GetJob::new(jobs.clone()).run(job).await {
            Ok(Some(found)) if matches!(found.job.state(), JobState::Queued) => {}
            // Cancelled while it waited (or otherwise no longer queued).
            Ok(_) => continue,
            // Its run reads the job too, and will fail cleanly if it can't.
            Err(e) => eprintln!("job worker: reading job {job}: {e}; running it anyway"),
        }
        // Spawned so a panic ends this job, not the worker.
        if let Err(e) = tokio::spawn(work).await {
            eprintln!("job {job} panicked: {e}");
            if let Err(e) = FailInterruptedJobs::new(jobs.clone())
                .run(job, CRASHED)
                .await
            {
                eprintln!("job worker: marking job {job} failed: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use app::{ports::jobs::JobRepository, testing::InMemoryJobRepository};
    use domain::{
        ids::JobId,
        job::{Job, JobKind, JobState},
    };
    use tokio::sync::oneshot;
    use uuid::Uuid;

    use super::{CRASHED, JobWorker};

    fn repo() -> &'static InMemoryJobRepository {
        Box::leak(Box::default())
    }

    async fn queued(repo: &InMemoryJobRepository, n: u128) -> JobId {
        let id = JobId::from_uuid(Uuid::from_u128(n));
        repo.save(&Job::new(id, JobKind::GenerateAudiobook))
            .await
            .unwrap();
        id
    }

    /// Work that records its start and end, taking longer the earlier it
    /// was submitted, so overlapping or reordered runs would show.
    fn step(
        log: &Arc<Mutex<Vec<String>>>,
        name: &'static str,
        ms: u64,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let log = Arc::clone(log);
        async move {
            log.lock().unwrap().push(format!("{name} start"));
            tokio::time::sleep(Duration::from_millis(ms)).await;
            log.lock().unwrap().push(format!("{name} end"));
        }
    }

    /// Resolves once every job submitted before it has finished.
    async fn drained(
        worker: &JobWorker<&'static InMemoryJobRepository>,
        repo: &InMemoryJobRepository,
        n: u128,
    ) {
        let id = queued(repo, n).await;
        let (done, wait) = oneshot::channel();
        worker.submit(id, async move {
            let _ = done.send(());
        });
        wait.await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn runs_jobs_one_at_a_time_in_submission_order() {
        let repo = repo();
        let worker = JobWorker::new(repo);
        let log = Arc::new(Mutex::new(Vec::new()));
        for (n, (name, ms)) in [("a", 60), ("b", 30), ("c", 1)].into_iter().enumerate() {
            let id = queued(repo, n as u128).await;
            worker.submit(id, step(&log, name, ms));
        }
        drained(&worker, repo, 99).await;

        assert_eq!(
            *log.lock().unwrap(),
            ["a start", "a end", "b start", "b end", "c start", "c end"]
        );
    }

    #[tokio::test]
    async fn skips_a_job_cancelled_while_it_waited() {
        let repo = repo();
        let worker = JobWorker::new(repo);
        let log = Arc::new(Mutex::new(Vec::new()));
        let first = queued(repo, 1).await;
        let second = queued(repo, 2).await;
        worker.submit(first, step(&log, "first", 20));
        worker.submit(second, step(&log, "second", 1));
        let mut job = repo.get(second).await.unwrap().unwrap();
        job.cancel().unwrap();
        repo.save(&job).await.unwrap();
        drained(&worker, repo, 99).await;

        assert_eq!(*log.lock().unwrap(), ["first start", "first end"]);
    }

    #[tokio::test]
    async fn a_panicking_job_is_failed_and_the_next_still_runs() {
        let repo = repo();
        let worker = JobWorker::new(repo);
        let log = Arc::new(Mutex::new(Vec::new()));
        let crashing = queued(repo, 1).await;
        let next = queued(repo, 2).await;
        worker.submit(crashing, async {
            panic!("boom");
        });
        worker.submit(next, step(&log, "next", 1));
        drained(&worker, repo, 99).await;

        assert_eq!(*log.lock().unwrap(), ["next start", "next end"]);
        assert_eq!(
            repo.get(crashing).await.unwrap().unwrap().state(),
            &JobState::Failed {
                reason: CRASHED.to_owned()
            }
        );
    }
}
