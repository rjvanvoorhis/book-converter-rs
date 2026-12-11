//! Long-running work, tracked as a job with a validated lifecycle.
//!
//! A [`Job`] only carries its identity, kind, and lifecycle state — the
//! parameters for a specific run (which book, which transcript, ...) are a
//! separate, not-yet-modeled concern.

use crate::ids::JobId;

/// Errors returned by [`Progress::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProgressError {
    /// `completed` was greater than `total`.
    #[error("completed ({completed}) exceeds total ({total})")]
    CompletedExceedsTotal {
        /// The invalid `completed` value.
        completed: u32,
        /// The `total` it exceeded.
        total: u32,
    },
}

/// How much of a running job's work is done, as a `completed` out of `total`
/// count of whatever unit that job kind tracks (segments, chapters, ...).
///
/// # Examples
///
/// ```
/// use domain::job::{Progress, ProgressError};
///
/// let progress = Progress::new(3, 10)?;
/// assert_eq!(progress.completed(), 3);
/// assert_eq!(progress.total(), 10);
/// assert!(!progress.is_complete());
///
/// assert!(matches!(
///     Progress::new(11, 10),
///     Err(ProgressError::CompletedExceedsTotal { .. })
/// ));
/// # Ok::<(), ProgressError>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    completed: u32,
    total: u32,
}

impl Progress {
    /// Creates a progress value.
    ///
    /// # Errors
    /// [`ProgressError::CompletedExceedsTotal`] if `completed > total`.
    pub fn new(completed: u32, total: u32) -> Result<Self, ProgressError> {
        if completed > total {
            return Err(ProgressError::CompletedExceedsTotal { completed, total });
        }

        Ok(Self { completed, total })
    }

    /// Returns the completed count.
    #[must_use]
    pub const fn completed(self) -> u32 {
        self.completed
    }

    /// Returns the total count.
    #[must_use]
    pub const fn total(self) -> u32 {
        self.total
    }

    /// Returns `true` if `completed` has reached a non-zero `total`.
    #[must_use]
    pub const fn is_complete(self) -> bool {
        self.total > 0 && self.completed == self.total
    }
}

/// Which use case a [`Job`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// Extracts a book's text from its source.
    ExtractBook,
    /// Detects and attributes dialogue to speakers.
    ExtractSpeakers,
    /// Renders an audiobook from scratch.
    GenerateAudiobook,
    /// Scrubs rendered clips for issues (dead air, noise artifacts) that
    /// warrant human review before deciding whether to regenerate.
    AnalyzeSegments,
    /// Re-renders specific segments.
    RegenerateSegments,
    /// Removes narration artifacts from existing segments.
    CleanSegments,
    /// Produces the finished m4b.
    FinalizeAudiobook,
    /// Renders a short sample clip for a voice.
    GenerateSample,
    /// Moves a finished m4b into the audiobook library.
    PublishAudiobook,
    /// Re-imports a book's source and lines its chapters up with the old
    /// ones.
    UpdateBook,
    /// Narrates a book's chapters a transcript doesn't cover yet.
    ExtendTranscript,
}

/// Errors returned by [`JobState`]'s transition methods and their [`Job`]
/// equivalents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// The attempted transition isn't valid from the current state. `self`
    /// is left unchanged.
    #[error("cannot {action} a job that is {from}")]
    InvalidTransition {
        /// A description of the state the job was actually in.
        from: &'static str,
        /// A description of the attempted transition.
        action: &'static str,
    },
}

/// A job's lifecycle. Each variant carries only the data valid in that
/// state — there is no separate status field with nullable extras.
///
/// # Examples
///
/// ```
/// use domain::job::{JobError, JobState, Progress};
///
/// let mut state = JobState::Queued;
///
/// // Only a queued job can start.
/// assert!(matches!(state.succeed(), Err(JobError::InvalidTransition { .. })));
/// assert_eq!(state, JobState::Queued);
///
/// state.start()?;
/// assert_eq!(state, JobState::Running { progress: Progress::default() });
///
/// state.advance(Progress::new(5, 10).unwrap())?;
/// assert_eq!(state, JobState::Running { progress: Progress::new(5, 10).unwrap() });
///
/// state.succeed()?;
/// assert_eq!(state, JobState::Succeeded);
///
/// // Succeeded is terminal.
/// assert!(matches!(state.cancel(), Err(JobError::InvalidTransition { .. })));
/// assert_eq!(state, JobState::Succeeded);
/// # Ok::<(), JobError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Enqueued, not yet running.
    Queued,
    /// Running, with the latest reported progress.
    Running {
        /// How much work is done so far.
        progress: Progress,
    },
    /// Finished successfully.
    Succeeded,
    /// Finished unsuccessfully.
    Failed {
        /// Why the job failed.
        reason: String,
    },
    /// Stopped before finishing, by request.
    Cancelled,
}

impl JobState {
    const fn label(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running { .. } => "running",
            Self::Succeeded => "succeeded",
            Self::Failed { .. } => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Transitions a queued job to running, with zero progress.
    ///
    /// # Errors
    /// [`JobError::InvalidTransition`] if not currently [`Self::Queued`].
    pub fn start(&mut self) -> Result<(), JobError> {
        match self {
            Self::Queued => {
                *self = Self::Running {
                    progress: Progress::default(),
                };
                Ok(())
            }
            other => Err(JobError::InvalidTransition {
                from: other.label(),
                action: "start",
            }),
        }
    }

    /// Updates a running job's progress.
    ///
    /// # Errors
    /// [`JobError::InvalidTransition`] if not currently [`Self::Running`].
    pub fn advance(&mut self, progress: Progress) -> Result<(), JobError> {
        match self {
            Self::Running { .. } => {
                *self = Self::Running { progress };
                Ok(())
            }
            other => Err(JobError::InvalidTransition {
                from: other.label(),
                action: "advance",
            }),
        }
    }

    /// Transitions a running job to succeeded.
    ///
    /// # Errors
    /// [`JobError::InvalidTransition`] if not currently [`Self::Running`].
    pub fn succeed(&mut self) -> Result<(), JobError> {
        match self {
            Self::Running { .. } => {
                *self = Self::Succeeded;
                Ok(())
            }
            other => Err(JobError::InvalidTransition {
                from: other.label(),
                action: "succeed",
            }),
        }
    }

    /// Transitions a running job to failed.
    ///
    /// # Errors
    /// [`JobError::InvalidTransition`] if not currently [`Self::Running`].
    pub fn fail(&mut self, reason: String) -> Result<(), JobError> {
        match self {
            Self::Running { .. } => {
                *self = Self::Failed { reason };
                Ok(())
            }
            other => Err(JobError::InvalidTransition {
                from: other.label(),
                action: "fail",
            }),
        }
    }

    /// Transitions a queued or running job to cancelled.
    ///
    /// # Errors
    /// [`JobError::InvalidTransition`] if already finished ([`Self::Succeeded`],
    /// [`Self::Failed`], or [`Self::Cancelled`]).
    pub fn cancel(&mut self) -> Result<(), JobError> {
        match self {
            Self::Queued | Self::Running { .. } => {
                *self = Self::Cancelled;
                Ok(())
            }
            other => Err(JobError::InvalidTransition {
                from: other.label(),
                action: "cancel",
            }),
        }
    }
}

/// A unit of long-running work: its identity, kind, and lifecycle state.
///
/// # Examples
///
/// ```
/// use domain::ids::JobId;
/// use domain::job::{Job, JobKind, JobState, Progress};
/// use uuid::Uuid;
///
/// let mut job = Job::new(JobId::from_uuid(Uuid::nil()), JobKind::GenerateAudiobook);
/// assert_eq!(job.state(), &JobState::Queued);
///
/// job.start()?;
/// job.advance(Progress::new(1, 2).unwrap())?;
/// job.succeed()?;
/// assert_eq!(job.state(), &JobState::Succeeded);
/// # Ok::<(), domain::job::JobError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    id: JobId,
    kind: JobKind,
    state: JobState,
}

impl Job {
    /// Creates a new, queued job.
    #[must_use]
    pub const fn new(id: JobId, kind: JobKind) -> Self {
        Self {
            id,
            kind,
            state: JobState::Queued,
        }
    }

    /// Returns the job's identifier.
    #[must_use]
    pub const fn id(&self) -> JobId {
        self.id
    }

    /// Returns the job's kind.
    #[must_use]
    pub const fn kind(&self) -> JobKind {
        self.kind
    }

    /// Returns the job's current lifecycle state.
    #[must_use]
    pub const fn state(&self) -> &JobState {
        &self.state
    }

    /// See [`JobState::start`].
    ///
    /// # Errors
    /// See [`JobState::start`].
    pub fn start(&mut self) -> Result<(), JobError> {
        self.state.start()
    }

    /// See [`JobState::advance`].
    ///
    /// # Errors
    /// See [`JobState::advance`].
    pub fn advance(&mut self, progress: Progress) -> Result<(), JobError> {
        self.state.advance(progress)
    }

    /// See [`JobState::succeed`].
    ///
    /// # Errors
    /// See [`JobState::succeed`].
    pub fn succeed(&mut self) -> Result<(), JobError> {
        self.state.succeed()
    }

    /// See [`JobState::fail`].
    ///
    /// # Errors
    /// See [`JobState::fail`].
    pub fn fail(&mut self, reason: String) -> Result<(), JobError> {
        self.state.fail(reason)
    }

    /// See [`JobState::cancel`].
    ///
    /// # Errors
    /// See [`JobState::cancel`].
    pub fn cancel(&mut self) -> Result<(), JobError> {
        self.state.cancel()
    }
}
