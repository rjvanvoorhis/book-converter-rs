use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::jobs::{cancel_job, list_jobs, Job, JobStatus};
use crate::components::{EmptyState, ErrorBanner, Glyph, Icon, IconSize, JobBadge, ProgressBar};

const POLL_MS: u64 = 2000;

/// A secondary monitor-and-cancel page over every job, regardless of kind.
/// Starting a job now always happens in context — extraction from the
/// Library page's "+ New audiobook", everything else from a book's own
/// pipeline page (`/books/:id`) — so this page no longer has a generic
/// "start a job" form.
#[component]
pub fn Jobs() -> impl IntoView {
    let jobs = RwSignal::new(Vec::<Job>::new());
    let error = RwSignal::new(None::<String>);
    let loaded = RwSignal::new(false);

    let refresh = move || {
        spawn_local(async move {
            match list_jobs().await {
                Ok(j) => {
                    jobs.set(j);
                    error.set(None);
                }
                Err(e) => error.set(Some(e.to_string())),
            }
            loaded.set(true);
        });
    };
    refresh();
    set_interval(refresh, std::time::Duration::from_millis(POLL_MS));

    let on_cancel = move |id: String| {
        spawn_local(async move {
            if let Err(e) = cancel_job(&id).await {
                error.set(Some(e.to_string()));
            }
            refresh();
        });
    };

    view! {
        <div class="page-header">
            <div class="page-header-text">
                <h1>"Jobs"</h1>
                <p>"Everything the worker is running, has run, or has queued."</p>
            </div>
        </div>
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}

        <section class="panel">
            <h2>"All jobs"</h2>
            <Show when=move || jobs.get().is_empty() && loaded.get()>
                <EmptyState
                    glyph=Glyph::Tasks
                    title="No jobs yet"
                    body="Extracting a book or generating an audiobook queues a job, and it shows up here."
                />
            </Show>
            <Show when=move || !jobs.get().is_empty()>
                <div class="table-wrap">
                    <table>
                        <thead>
                            <tr>
                                <th>"Kind"</th>
                                <th>"Status"</th>
                                <th>"Progress"</th>
                                <th>"Result"</th>
                                <th class="col-actions"></th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || {
                                jobs.get()
                                    .into_iter()
                                    .map(|job| {
                                        let result_href = job.result_link().map(|l| l.href.clone());
                                        let cancellable = job.is_cancellable();
                                        let id = job.id.clone();
                                        // The reason lives beside the badge, not inside
                                        // it — a badge is scanned, a reason is read.
                                        let reason = match &job.status {
                                            JobStatus::Failed { reason } => Some(reason.clone()),
                                            _ => None,
                                        };
                                        let progress = match &job.status {
                                            JobStatus::Running { completed, total } => {
                                                Some((*completed, *total))
                                            }
                                            _ => None,
                                        };
                                        view! {
                                            <tr>
                                                <td>{job.kind.clone()}</td>
                                                <td>
                                                    <div class="stack-tight">
                                                        <JobBadge status=job.status.clone() />
                                                        {reason
                                                            .map(|r| {
                                                                view! { <span class="hint">{r}</span> }
                                                            })}
                                                    </div>
                                                </td>
                                                <td>
                                                    {progress
                                                        .map_or_else(
                                                            || view! { <span class="hint">"—"</span> }.into_any(),
                                                            |(completed, total)| {
                                                                view! {
                                                                    <ProgressBar
                                                                        completed=RwSignal::new(completed)
                                                                        total=RwSignal::new(total)
                                                                        label="Job progress"
                                                                    />
                                                                }
                                                                    .into_any()
                                                            },
                                                        )}
                                                </td>
                                                <td>
                                                    {result_href
                                                        .map_or_else(
                                                            || view! { <span class="hint">"—"</span> }.into_any(),
                                                            |href| {
                                                                view! {
                                                                    <a href=href>
                                                                        "View"
                                                                        <Icon
                                                                            glyph=Glyph::ArrowRight
                                                                            size=IconSize::Sm
                                                                        />
                                                                    </a>
                                                                }
                                                                    .into_any()
                                                            },
                                                        )}
                                                </td>
                                                <td class="col-actions">
                                                    {cancellable
                                                        .then(|| {
                                                            let id = id.clone();
                                                            view! {
                                                                <button
                                                                    class="btn btn-ghost btn-sm"
                                                                    on:click=move |_| on_cancel(id.clone())
                                                                >
                                                                    "Cancel"
                                                                </button>
                                                            }
                                                        })}
                                                </td>
                                            </tr>
                                        }
                                    })
                                    .collect_view()
                            }}
                        </tbody>
                    </table>
                </div>
            </Show>
        </section>
    }
}
