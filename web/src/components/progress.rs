//! A determinate or indeterminate progress bar for a running job.
//!
//! Every long-running action in this app is a job that reports
//! `domain::job::Progress { completed, total }`, polled over
//! `GET /jobs/{id}`. Pages used to render that as bare text
//! (`"Rendering segments… 3/10"`), which is unreadable at a glance and gives
//! no sense of how much is left.

use leptos::prelude::*;

/// Progress for a running job.
///
/// `total == 0` is `Progress::default()` — set the instant a job starts,
/// while the worker is still preflighting and segmenting and has no real
/// count yet. That is rendered as an *indeterminate* bar rather than "0/0",
/// which would read as stalled.
///
/// ```ignore
/// view! { <ProgressBar completed=34 total=120 label="Rendering segments" /> }
/// view! { <ProgressBar completed=0 total=0 label="Preparing" /> }
/// ```
#[component]
pub fn ProgressBar(
    /// Units of work finished.
    #[prop(into)]
    completed: Signal<u32>,
    /// Total units, or `0` when not yet known.
    #[prop(into)]
    total: Signal<u32>,
    /// What is being worked through, e.g. `"Rendering segments"`. Shown as
    /// the bar's accessible name.
    #[prop(optional, into)]
    label: Option<String>,
) -> impl IntoView {
    let indeterminate = move || total.get() == 0;

    let wrapper_class = move || {
        if indeterminate() {
            "progress progress-indeterminate"
        } else {
            "progress"
        }
    };

    let fill_style = move || {
        let total = total.get();
        if total == 0 {
            // Width comes from the animation, not from a percentage.
            String::new()
        } else {
            let pct = (f64::from(completed.get().min(total)) / f64::from(total)) * 100.0;
            format!("width: {pct:.1}%")
        }
    };

    let count = move || {
        if indeterminate() {
            "working…".to_string()
        } else {
            format!("{}/{}", completed.get(), total.get())
        }
    };

    view! {
        <div class=wrapper_class>
            <div
                class="progress-track"
                role="progressbar"
                aria-label=label
                aria-valuemin="0"
                aria-valuemax=move || (!indeterminate()).then(|| total.get().to_string())
                aria-valuenow=move || (!indeterminate()).then(|| completed.get().to_string())
            >
                <div class="progress-fill" style=fill_style></div>
            </div>
            <span class="progress-count">{count}</span>
        </div>
    }
}
