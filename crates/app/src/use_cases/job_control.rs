//! `GetJob`, `ListJobs`, `CancelJob`, `DeleteJob`, `FailInterruptedJobs`.

use domain::{
    ids::JobId,
    job::{JobError, JobState},
};

use crate::ports::jobs::{JobQueue, JobQueueError, JobRecord, JobRepository, JobRepositoryError};

/// Returns a single [`Job`](domain::job::Job) with its recorded times and book.
pub struct GetJob<R> {
    repo: R,
}

impl<R: JobRepository> GetJob<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the job with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::InMemoryJobRepository;
    /// use app::use_cases::job_control::GetJob;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let id = JobId::from_uuid(Uuid::nil());
    /// repo.save(&Job::new(id, JobKind::GenerateAudiobook)).await?;
    ///
    /// let job = GetJob::new(&repo).run(id).await?;
    /// assert_eq!(job.unwrap().job.kind(), JobKind::GenerateAudiobook);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: JobId) -> Result<Option<JobRecord>, JobRepositoryError> {
        self.repo.record(id).await
    }
}

/// Lists every known [`Job`](domain::job::Job) with its recorded times, newest first.
pub struct ListJobs<R> {
    repo: R,
}

impl<R: JobRepository> ListJobs<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every known job, newest created first. Jobs with no recorded
    /// time come last; ties are broken by job id so the order is
    /// deterministic.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::InMemoryJobRepository;
    /// use app::use_cases::job_control::ListJobs;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let first = JobId::from_uuid(Uuid::from_u128(2));
    /// let second = JobId::from_uuid(Uuid::from_u128(1));
    /// repo.save(&Job::new(first, JobKind::ExtractBook)).await?;
    /// repo.save(&Job::new(second, JobKind::ExtractBook)).await?;
    ///
    /// let jobs = ListJobs::new(&repo).run().await?;
    /// assert_eq!(jobs.len(), 2);
    /// // Saved second, so listed first.
    /// assert_eq!(jobs[0].job.id(), second);
    /// assert_eq!(jobs[1].job.id(), first);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self) -> Result<Vec<JobRecord>, JobRepositoryError> {
        let mut records = self.repo.list().await?;
        // `Option`'s ordering puts `None` first, so comparing in reverse puts
        // the newest first and the untimed last.
        records.sort_by(|a, b| {
            b.created_ms
                .cmp(&a.created_ms)
                .then_with(|| a.job.id().cmp(&b.job.id()))
        });
        Ok(records)
    }
}

/// Errors returned by [`DeleteJob::run`].
#[derive(Debug, thiserror::Error)]
pub enum DeleteJobError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    NotFound(JobId),
    /// The job is still queued or running.
    #[error("job {0} is still queued or running; cancel it first")]
    NotFinished(JobId),
    /// The repository failed.
    #[error(transparent)]
    Repository(#[from] JobRepositoryError),
}

/// Deletes a finished [`Job`](domain::job::Job)'s record. What the job produced is untouched.
pub struct DeleteJob<R> {
    repo: R,
}

impl<R: JobRepository> DeleteJob<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Deletes the job with `id` if it has finished (`Succeeded`, `Failed`
    /// or `Cancelled`).
    ///
    /// # Errors
    /// See [`DeleteJobError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::InMemoryJobRepository;
    /// use app::use_cases::job_control::{DeleteJob, DeleteJobError};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let done = JobId::from_uuid(Uuid::from_u128(1));
    /// let queued = JobId::from_uuid(Uuid::from_u128(2));
    /// let mut job = Job::new(done, JobKind::ExtractBook);
    /// job.start()?;
    /// job.succeed()?;
    /// repo.save(&job).await?;
    /// repo.save(&Job::new(queued, JobKind::ExtractBook)).await?;
    ///
    /// // A finished job is deleted.
    /// DeleteJob::new(&repo).run(done).await?;
    /// assert!(repo.get(done).await?.is_none());
    ///
    /// // A queued one is refused and stays.
    /// let err = DeleteJob::new(&repo).run(queued).await.unwrap_err();
    /// assert!(matches!(err, DeleteJobError::NotFinished(id) if id == queued));
    /// assert!(repo.get(queued).await?.is_some());
    ///
    /// // A missing one is not found.
    /// let err = DeleteJob::new(&repo).run(done).await.unwrap_err();
    /// assert!(matches!(err, DeleteJobError::NotFound(id) if id == done));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: JobId) -> Result<(), DeleteJobError> {
        let job = self
            .repo
            .get(id)
            .await?
            .ok_or(DeleteJobError::NotFound(id))?;
        if matches!(job.state(), JobState::Queued | JobState::Running { .. }) {
            return Err(DeleteJobError::NotFinished(id));
        }
        self.repo.delete(id).await?;
        Ok(())
    }
}

/// Errors returned by [`CancelJob::run`].
#[derive(Debug, thiserror::Error)]
pub enum CancelJobError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    NotFound(JobId),
    /// The job isn't in a cancellable state (already finished).
    #[error(transparent)]
    Transition(#[from] JobError),
    /// The repository failed to read or save the job.
    #[error(transparent)]
    Repository(#[from] JobRepositoryError),
    /// The queue failed to stop the job's in-flight work.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Cancels a queued or running [`Job`](domain::job::Job).
pub struct CancelJob<R, Q> {
    repo: R,
    queue: Q,
}

impl<R: JobRepository, Q: JobQueue> CancelJob<R, Q> {
    /// Creates the use case over `repo` and `queue`.
    pub const fn new(repo: R, queue: Q) -> Self {
        Self { repo, queue }
    }

    /// Transitions the job with `id` to [`domain::job::JobState::Cancelled`]
    /// (see [`Job::cancel`](domain::job::Job::cancel)), persists it, and asks the queue to stop any
    /// in-flight work for it.
    ///
    /// # Errors
    /// See [`CancelJobError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository};
    /// use app::use_cases::job_control::CancelJob;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let id = JobId::from_uuid(Uuid::nil());
    /// repo.save(&Job::new(id, JobKind::GenerateAudiobook)).await?;
    ///
    /// CancelJob::new(&repo, &queue).run(id).await?;
    ///
    /// assert_eq!(repo.get(id).await?.unwrap().state(), &JobState::Cancelled);
    /// assert!(queue.was_cancelled(id));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: JobId) -> Result<(), CancelJobError> {
        let mut job = self
            .repo
            .get(id)
            .await?
            .ok_or(CancelJobError::NotFound(id))?;
        job.cancel()?;
        self.repo.save(&job).await?;
        self.queue.cancel(id).await?;
        Ok(())
    }
}

/// Marks jobs whose work was lost as [`JobState::Failed`], so they don't sit
/// in `Queued` or `Running` forever.
///
/// Jobs run inside the server process, and their parameters live only in
/// memory, so a job that was queued or running when the process stopped will
/// never be picked up again. The server calls [`run_all`](Self::run_all) once
/// at startup, before it accepts requests; the worker calls
/// [`run`](Self::run) for one job whose work panicked.
///
/// A `Queued` job is started and then failed: the domain only fails a
/// running job, since every other failure happens during the run.
pub struct FailInterruptedJobs<R> {
    repo: R,
}

impl<R: JobRepository> FailInterruptedJobs<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Fails every `Queued` or `Running` job with `reason`, and returns their
    /// ids. Finished jobs are untouched.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails. Jobs failed before
    /// the error stay failed.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind, JobState, Progress};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::InMemoryJobRepository;
    /// use app::use_cases::job_control::FailInterruptedJobs;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let queued = JobId::from_uuid(Uuid::from_u128(1));
    /// let running = JobId::from_uuid(Uuid::from_u128(2));
    /// let done = JobId::from_uuid(Uuid::from_u128(3));
    /// repo.save(&Job::new(queued, JobKind::GenerateAudiobook)).await?;
    /// let mut job = Job::new(running, JobKind::FinalizeAudiobook);
    /// job.start()?;
    /// job.advance(Progress::new(3, 10)?)?;
    /// repo.save(&job).await?;
    /// let mut job = Job::new(done, JobKind::ExtractBook);
    /// job.start()?;
    /// job.succeed()?;
    /// repo.save(&job).await?;
    ///
    /// let failed = FailInterruptedJobs::new(&repo).run_all("the server restarted").await?;
    ///
    /// assert_eq!(failed, vec![queued, running]);
    /// for id in [queued, running] {
    ///     assert_eq!(
    ///         repo.get(id).await?.unwrap().state(),
    ///         &JobState::Failed { reason: "the server restarted".to_owned() }
    ///     );
    /// }
    /// assert_eq!(repo.get(done).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run_all(&self, reason: &str) -> Result<Vec<JobId>, JobRepositoryError> {
        let mut ids: Vec<JobId> = self
            .repo
            .list()
            .await?
            .into_iter()
            .map(|record| record.job)
            .filter(|job| matches!(job.state(), JobState::Queued | JobState::Running { .. }))
            .map(|job| job.id())
            .collect();
        ids.sort();
        let mut failed = Vec::with_capacity(ids.len());
        for id in ids {
            if self.run(id, reason).await? {
                failed.push(id);
            }
        }
        Ok(failed)
    }

    /// Fails the job with `id` with `reason` if it is `Queued` or `Running`;
    /// returns whether it did. A missing or finished job is left alone.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::JobId;
    /// use domain::job::{Job, JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::InMemoryJobRepository;
    /// use app::use_cases::job_control::FailInterruptedJobs;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryJobRepository::default();
    /// let id = JobId::from_uuid(Uuid::nil());
    /// let mut job = Job::new(id, JobKind::GenerateAudiobook);
    /// job.start()?;
    /// repo.save(&job).await?;
    ///
    /// let fail = FailInterruptedJobs::new(&repo);
    /// assert!(fail.run(id, "the job crashed").await?);
    /// // Already failed, so a second call changes nothing.
    /// assert!(!fail.run(id, "again").await?);
    /// assert_eq!(
    ///     repo.get(id).await?.unwrap().state(),
    ///     &JobState::Failed { reason: "the job crashed".to_owned() }
    /// );
    /// // A missing job is not an error.
    /// assert!(!fail.run(JobId::from_uuid(Uuid::from_u128(9)), "gone").await?);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: JobId, reason: &str) -> Result<bool, JobRepositoryError> {
        let Some(mut job) = self.repo.get(id).await? else {
            return Ok(false);
        };
        if matches!(job.state(), JobState::Queued) && job.start().is_err() {
            return Ok(false);
        }
        if job.fail(reason.to_owned()).is_err() {
            // Already finished.
            return Ok(false);
        }
        self.repo.save(&job).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use domain::{
        ids::JobId,
        job::{Job, JobKind},
    };
    use uuid::Uuid;

    use super::{CancelJob, CancelJobError};
    use crate::{
        ports::jobs::JobRepository,
        testing::{InMemoryJobQueue, InMemoryJobRepository},
    };

    #[tokio::test]
    async fn cancel_job_not_found() {
        let repo = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = CancelJob::new(&repo, &queue)
            .run(missing)
            .await
            .unwrap_err();
        assert!(matches!(err, CancelJobError::NotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn cancel_job_rejects_already_finished_job() {
        let repo = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
        let id = JobId::from_uuid(Uuid::nil());
        let mut job = Job::new(id, JobKind::GenerateAudiobook);
        job.start().unwrap();
        job.succeed().unwrap();
        repo.save(&job).await.unwrap();

        let err = CancelJob::new(&repo, &queue).run(id).await.unwrap_err();
        assert!(matches!(err, CancelJobError::Transition(_)));
        assert!(!queue.was_cancelled(id));
    }
}
