//! Shared UI primitives.
//!
//! Anything that encodes a *visual or semantic convention* lives here rather
//! than being spelled out per page: icons, status badges, alerts, progress,
//! empty states. Plain structural markup (a `.panel`, a `.row`, a form) stays
//! inline in the page, styled by the classes `style.css` defines — see
//! `docs/ui-styleguide.md` for which is which and why.

mod badge;
mod dict_editor;
mod empty;
mod icon;
mod progress;
mod sidebar;
mod status;
mod vocab;

pub use badge::{Badge, Tag, Tone};
pub use dict_editor::{DictEntries, DictEntriesEditor};
pub use empty::EmptyState;
pub use icon::{Glyph, Icon, IconSize};
pub use progress::ProgressBar;
pub use sidebar::Sidebar;
pub use status::{Alert, ErrorBanner};
pub use vocab::{AnalysisBadge, FinalizedBadge, JobBadge, ReviewBadge};
