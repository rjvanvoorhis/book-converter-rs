use leptos::prelude::*;
use leptos::task::spawn_local;

use wasm_bindgen::JsValue;

use crate::api::jobs::{cancel_job, delete_job, list_jobs, Job, JobStatus};
use crate::components::{
    job_kind_label, job_status_look, EmptyState, ErrorBanner, FilterToggle, Glyph, Icon, IconSize,
    JobBadge, MenuOption, MenuSelect, ProgressBar, Tone,
};

const POLL_MS: u64 = 2000;
const DAY_MS: f64 = 86_400_000.0;

/// The `Status` filter's value for a job.
fn status_key(status: &JobStatus) -> &'static str {
    match status {
        JobStatus::Queued => "queued",
        JobStatus::Running { .. } => "running",
        JobStatus::Succeeded => "succeeded",
        JobStatus::Failed { .. } => "failed",
        JobStatus::Cancelled => "cancelled",
    }
}

const STATUS_KEYS: [&str; 5] = ["queued", "running", "succeeded", "failed", "cancelled"];

/// The "Finished" menu's options: days, label. 0 is "any time".
const AGES: [(u32, &str); 4] = [
    (0, "Finished any time"),
    (1, "Older than a day"),
    (7, "Older than a week"),
    (30, "Older than 30 days"),
];

/// The status vocabulary's tone, glyph, and label for a status filter key.
fn status_look(key: &str) -> (Tone, Glyph, &'static str) {
    let sample = match key {
        "queued" => JobStatus::Queued,
        "running" => JobStatus::Running {
            completed: 0,
            total: 0,
        },
        "failed" => JobStatus::Failed {
            reason: String::new(),
        },
        "cancelled" => JobStatus::Cancelled,
        _ => JobStatus::Succeeded,
    };
    job_status_look(&sample)
}

/// Selects `value`, or clears the filter if it was already selected.
fn toggle(filter: RwSignal<String>, value: &str) {
    if filter.get_untracked() == value {
        filter.set(String::new());
    } else {
        filter.set(value.to_owned());
    }
}

/// Whether `job` passes the three filters. `kind` and `status` are empty for
/// "all"; `age_days` is 0 for "any time", else only finished jobs whose
/// recorded finish time is older than that many days match.
fn matches_filters(job: &Job, kind: &str, status: &str, age_days: u32) -> bool {
    if !kind.is_empty() && job.kind != kind {
        return false;
    }
    if !status.is_empty() && status_key(&job.status) != status {
        return false;
    }
    if age_days > 0 {
        let cutoff = js_sys::Date::now() - f64::from(age_days) * DAY_MS;
        // Precision loss is irrelevant at millisecond-epoch magnitudes.
        #[allow(clippy::cast_precision_loss)]
        return job.is_finished() && job.finished_ms.is_some_and(|ms| (ms as f64) < cutoff);
    }
    true
}

/// A job's creation time in the browser's locale, or "—" if none was recorded.
fn created_label(job: &Job) -> String {
    #[allow(clippy::cast_precision_loss)]
    job.created_ms.map_or_else(
        || "—".to_owned(),
        |ms| {
            js_sys::Date::new(&JsValue::from_f64(ms as f64))
                .to_locale_string("default", &JsValue::UNDEFINED)
                .into()
        },
    )
}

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
    let kind_filter = RwSignal::new(String::new());
    let status_filter = RwSignal::new(String::new());
    // The "Finished" menu's value: a day count as text, "0" for any time.
    let age_filter = RwSignal::new("0".to_owned());
    let age_days = move || age_filter.get().parse::<u32>().unwrap_or(0);
    let bulk_deleting = RwSignal::new(false);

    let visible = move || {
        let (kind, status, age) = (kind_filter.get(), status_filter.get(), age_days());
        jobs.get()
            .into_iter()
            .filter(|j| matches_filters(j, &kind, &status, age))
            .collect::<Vec<_>>()
    };
    let deletable = move || visible().into_iter().filter(Job::is_finished).count();
    // An option's count applies the *other* filters, so it says how many rows
    // choosing it would show. A `Some` overrides that filter (`Some("")` /
    // `Some(0)` = all); `None` keeps the current selection.
    let count_matching = move |kind: Option<&str>, status: Option<&str>, age: Option<u32>| {
        let kind = kind.map_or_else(|| kind_filter.get(), ToOwned::to_owned);
        let status = status.map_or_else(|| status_filter.get(), ToOwned::to_owned);
        let age = age.unwrap_or_else(age_days);
        jobs.with(|js| {
            js.iter()
                .filter(|j| matches_filters(j, &kind, &status, age))
                .count()
        })
    };
    // Kinds present, most common first. Ordered by the unfiltered totals so
    // the menu doesn't reshuffle as other filters change.
    let kinds = move || {
        jobs.with(|js| {
            let mut totals: Vec<(String, usize)> = Vec::new();
            for job in js {
                match totals.iter_mut().find(|(k, _)| *k == job.kind) {
                    Some((_, n)) => *n += 1,
                    None => totals.push((job.kind.clone(), 1)),
                }
            }
            totals.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            totals.into_iter().map(|(k, _)| k).collect::<Vec<_>>()
        })
    };
    // Statuses present, in lifecycle order.
    let statuses = move || {
        jobs.with(|js| {
            STATUS_KEYS
                .into_iter()
                .filter(|key| js.iter().any(|j| status_key(&j.status) == *key))
                .collect::<Vec<_>>()
        })
    };

    let kind_options = Signal::derive(move || {
        let mut options = vec![MenuOption {
            value: String::new(),
            label: "All kinds".to_owned(),
            count: Some(count_matching(Some(""), None, None)),
        }];
        options.extend(kinds().into_iter().map(|kind| MenuOption {
            label: job_kind_label(&kind),
            count: Some(count_matching(Some(&kind), None, None)),
            value: kind,
        }));
        options
    });
    let age_options = Signal::derive(move || {
        AGES.iter()
            .map(|&(days, label)| MenuOption {
                value: days.to_string(),
                label: label.to_owned(),
                count: Some(count_matching(None, None, Some(days))),
            })
            .collect::<Vec<_>>()
    });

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

    let on_delete = move |id: String| {
        spawn_local(async move {
            if let Err(e) = delete_job(&id).await {
                error.set(Some(e.to_string()));
            }
            refresh();
        });
    };

    let on_delete_matching = move |_| {
        let ids: Vec<String> = visible()
            .into_iter()
            .filter(Job::is_finished)
            .map(|j| j.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let confirmed = window()
            .confirm_with_message(&format!(
                "Delete {} finished jobs? This removes only the job records, not anything \
                 they produced.",
                ids.len()
            ))
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        bulk_deleting.set(true);
        spawn_local(async move {
            for id in ids {
                if let Err(e) = delete_job(&id).await {
                    error.set(Some(e.to_string()));
                    break;
                }
            }
            bulk_deleting.set(false);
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
            <h2>
                {move || format!("Jobs ({} of {})", visible().len(), jobs.get().len())}
            </h2>
            <Show when=move || !jobs.get().is_empty()>
                <div class="filter-line">
                    <div class="text-toggles" role="group" aria-label="Status">
                        <FilterToggle
                            label="All"
                            count=Signal::derive(move || count_matching(None, Some(""), None))
                            pressed=Signal::derive(move || status_filter.get().is_empty())
                            on_click=move || status_filter.set(String::new())
                        />
                        {move || {
                            statuses()
                                .into_iter()
                                .map(|key| {
                                    let (tone, glyph, label) = status_look(key);
                                    view! {
                                        <FilterToggle
                                            label=label
                                            glyph=glyph
                                            tone=tone
                                            count=Signal::derive(move || count_matching(None, Some(key), None))
                                            pressed=Signal::derive(move || status_filter.get() == key)
                                            on_click=move || toggle(status_filter, key)
                                        />
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                    <div class="cluster">
                        <MenuSelect name="Kind" options=kind_options value=kind_filter />
                        <MenuSelect name="Finished" options=age_options value=age_filter />
                        <button
                            class="btn btn-danger btn-sm"
                            disabled=move || bulk_deleting.get() || deletable() == 0
                            on:click=on_delete_matching
                        >
                            {move || {
                                if bulk_deleting.get() {
                                    view! {
                                        <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                        "Deleting…"
                                    }
                                        .into_any()
                                } else {
                                    view! {
                                        <Icon glyph=Glyph::Trash size=IconSize::Sm />
                                        {format!("Delete {} finished", deletable())}
                                    }
                                        .into_any()
                                }
                            }}
                        </button>
                    </div>
                </div>
                <Show when=move || visible().is_empty()>
                    <p class="hint">"No jobs match these filters."</p>
                </Show>
            </Show>
            <Show when=move || jobs.get().is_empty() && loaded.get()>
                <EmptyState
                    glyph=Glyph::Tasks
                    title="No jobs yet"
                    body="Extracting a book or generating an audiobook queues a job, and it shows up here."
                />
            </Show>
            <Show when=move || !visible().is_empty()>
                <div class="table-wrap">
                    <table>
                        <thead>
                            <tr>
                                <th>"Kind"</th>
                                <th>"Book"</th>
                                <th>"Created"</th>
                                <th>"Status"</th>
                                <th>"Progress"</th>
                                <th>"Result"</th>
                                <th class="col-actions"></th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || {
                                visible()
                                    .into_iter()
                                    .map(|job| {
                                        let result_href = job.result_link().map(|l| l.href.clone());
                                        let cancellable = job.is_cancellable();
                                        let finished = job.is_finished();
                                        let created = created_label(&job);
                                        let kind_label = job_kind_label(&job.kind);
                                        let book = job.book.clone();
                                        // Tells rows of one kind apart for a screen reader.
                                        let delete_label = book.as_ref().map_or_else(
                                            || format!("Delete job {kind_label}"),
                                            |b| format!("Delete job {kind_label}: {}", b.title),
                                        );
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
                                                <td>{kind_label}</td>
                                                <td>
                                                    {book
                                                        .map_or_else(
                                                            || view! { <span class="hint">"—"</span> }.into_any(),
                                                            |b| {
                                                                view! {
                                                                    <a href=format!("/books/{}", b.id)>{b.title}</a>
                                                                }
                                                                    .into_any()
                                                            },
                                                        )}
                                                </td>
                                                <td class="numeric">{created}</td>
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
                                                    {finished
                                                        .then(|| {
                                                            let id = id.clone();
                                                            view! {
                                                                <button
                                                                    class="btn btn-ghost btn-icon btn-sm"
                                                                    aria-label=delete_label.clone()
                                                                    on:click=move |_| on_delete(id.clone())
                                                                >
                                                                    <Icon glyph=Glyph::Trash size=IconSize::Sm />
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
