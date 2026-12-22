//! The one next step a generated audiobook offers, shared by the book page's
//! "Already generated" table and the Library page's Action column, so both
//! label it, confirm it, and request it the same way.

use crate::api::jobs::CreateJob;

/// What an action's button says while its job waits behind other jobs on
/// the server's worker (shown as "Queued…", with no progress bar).
pub const QUEUED_LABEL: &str = "Queued";

/// The one next step a generated audiobook offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptAction {
    Narrate,
    Finalize,
    Send,
    Replace,
}

impl TranscriptAction {
    #[must_use]
    pub const fn button_label(self) -> &'static str {
        match self {
            Self::Narrate => "Narrate new chapters",
            Self::Finalize => "Finalize",
            Self::Send => "Send to library",
            Self::Replace => "Replace in library",
        }
    }

    /// What the progress bar says while the job runs.
    #[must_use]
    pub const fn job_label(self) -> &'static str {
        match self {
            Self::Narrate => "Narrating new chapters",
            Self::Finalize => "Finalizing",
            Self::Send | Self::Replace => "Sending to the library",
        }
    }

    /// The confirm shown first, as on the audit page; `None` runs at once.
    /// `first_finalize`: the transcript has never been finalized.
    /// `in_library`: its audio is the copy in the library.
    #[must_use]
    pub const fn confirm_message(
        self,
        first_finalize: bool,
        in_library: bool,
    ) -> Option<&'static str> {
        match self {
            Self::Narrate | Self::Send => None,
            Self::Finalize if first_finalize => Some(
                "Finalize this audiobook? Each segment's audio is deleted afterwards, \
                 so segments can no longer be played, analyzed, or regenerated.",
            ),
            Self::Finalize if in_library => Some(
                "Finalize the changes to this audiobook? \
                 The new chapters' segment audio is deleted afterwards. \
                 The copy in your library is replaced.",
            ),
            Self::Finalize => Some(
                "Finalize the changes to this audiobook? \
                 The new chapters' segment audio is deleted afterwards.",
            ),
            Self::Replace => Some(
                "Replace the version in your library with this one? \
                 The other version's audio comes back to this computer.",
            ),
        }
    }

    /// The job that carries this action out on `transcript`.
    #[must_use]
    pub fn request(self, transcript: String) -> CreateJob {
        match self {
            Self::Narrate => CreateJob::ExtendTranscript { transcript },
            Self::Finalize => CreateJob::FinalizeAudiobook { transcript },
            Self::Send | Self::Replace => CreateJob::PublishAudiobook {
                transcript,
                series: None,
                replace: self == Self::Replace,
            },
        }
    }

    /// Asks the user to confirm, when this action has a confirm. `true`
    /// means go ahead.
    #[must_use]
    pub fn confirmed(self, first_finalize: bool, in_library: bool) -> bool {
        self.confirm_message(first_finalize, in_library)
            .is_none_or(|message| {
                leptos::prelude::window()
                    .confirm_with_message(message)
                    .unwrap_or(false)
            })
    }
}
