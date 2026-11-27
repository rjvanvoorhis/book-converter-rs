use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};

use crate::api::library::{
    add_book_to_series, delete_series, get_series, list_books, rename_series, reorder_series,
    BookSummary, Membership, Series,
};
use crate::components::{EmptyState, ErrorBanner, Glyph, Icon, IconSize, Tag};

#[component]
pub fn SeriesDetail() -> impl IntoView {
    let params = use_params_map();
    let series = RwSignal::new(None::<Series>);
    let all_books = RwSignal::new(Vec::<BookSummary>::new());
    let error = RwSignal::new(None::<String>);
    let new_book_id = RwSignal::new(String::new());
    let rename_input = RwSignal::new(String::new());

    spawn_local(async move {
        match list_books().await {
            Ok(b) => all_books.set(b),
            Err(e) => error.set(Some(e.to_string())),
        }
    });

    let reload = move || {
        let Some(id) = params.read_untracked().get("id") else {
            return;
        };
        spawn_local(async move {
            match get_series(&id).await {
                Ok(s) => {
                    rename_input.set(s.name.clone());
                    series.set(Some(s));
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload();

    let navigate = use_navigate();
    let rename = move |_| {
        let Some(id) = params.read_untracked().get("id") else {
            return;
        };
        let name = rename_input.get();
        if name.is_empty() {
            return;
        }
        spawn_local(async move {
            match rename_series(&id, &name).await {
                Ok(s) => series.set(Some(s)),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    let remove = move |_| {
        let Some(id) = params.read_untracked().get("id") else {
            return;
        };
        let navigate = navigate.clone();
        spawn_local(async move {
            match delete_series(&id).await {
                Ok(()) => navigate("/library", Default::default()),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    let add_book = move |_| {
        let Some(id) = params.read_untracked().get("id") else {
            return;
        };
        let book_id = new_book_id.get();
        if book_id.is_empty() {
            return;
        }
        spawn_local(async move {
            match add_book_to_series(&id, &book_id).await {
                Ok(s) => {
                    series.set(Some(s));
                    new_book_id.set(String::new());
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    let move_book = move |from: usize, to: usize| {
        let Some(id) = params.read_untracked().get("id") else {
            return;
        };
        let Some(Membership::Ordered { books }) = series.get().map(|s| s.members) else {
            return;
        };
        let mut order = books;
        if to >= order.len() {
            return;
        }
        order.swap(from, to);
        spawn_local(async move {
            match reorder_series(&id, &order).await {
                Ok(s) => series.set(Some(s)),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    view! {
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}
        {move || series.get().map(|s| {
            let ordered = matches!(s.members, Membership::Ordered { .. });
            let books = s.members.books().to_vec();
            view! {
                <div class="page-header">
                    <div class="page-header-text">
                        <h1>{s.name.clone()}</h1>
                        <div class="row-meta">
                            <Tag label=if ordered { "ordered" } else { "unordered" } />
                            <span class="meta-sep"></span>
                            <span class="numeric">
                                {format!("{} book(s)", books.len())}
                            </span>
                        </div>
                    </div>
                </div>

                <section class="panel">
                    <h2>"Series"</h2>
                    <div class="inline-form">
                        <input type="text" bind:value=rename_input />
                        <button class="btn" on:click=rename>
                            <Icon glyph=Glyph::Edit size=IconSize::Sm />
                            "Rename"
                        </button>
                        <button
                            class="btn btn-danger"
                            on:click={
                                let remove = remove.clone();
                                move |ev| remove(ev)
                            }
                        >
                            <Icon glyph=Glyph::Trash size=IconSize::Sm />
                            "Delete series"
                        </button>
                    </div>
                </section>

                <section class="panel">
                    <h2>"Books"</h2>
                    {ordered
                        .then(|| {
                            view! {
                                <p class="hint">
                                    "This series is ordered — use the arrows to set reading order."
                                </p>
                            }
                        })}
                    <div class="inline-form">
                        <select on:change=move |ev| new_book_id.set(event_target_value(&ev))>
                            <option value="">"Select a book to add…"</option>
                            {
                                let books = books.clone();
                                move || {
                                    all_books
                                        .get()
                                        .into_iter()
                                        .filter(|b| !books.contains(&b.id))
                                        .map(|b| {
                                            let is_selected = b.id == new_book_id.get();
                                            view! {
                                                <option value=b.id.clone() selected=is_selected>
                                                    {format!("{} — {}", b.title, b.author)}
                                                </option>
                                            }
                                        })
                                        .collect_view()
                                }
                            }
                        </select>
                        <button class="btn btn-primary" on:click=add_book>
                            <Icon glyph=Glyph::Plus size=IconSize::Sm />
                            "Add book"
                        </button>
                    </div>

                    <Show when={
                        let books = books.clone();
                        move || books.is_empty()
                    }>
                        <EmptyState
                            glyph=Glyph::Book
                            title="No books in this series"
                            body="Add one from the picker above."
                        />
                    </Show>
                    <ol class="list">
                        {books
                            .iter()
                            .enumerate()
                            .map(|(i, book_id)| {
                                let href = format!("/books/{book_id}");
                                let last = i + 1 >= books.len();
                                // Resolve the id to a real title; a bare
                                // `BookId` is an opaque handle, never a label.
                                let book_id = book_id.clone();
                                let title = {
                                    let book_id = book_id.clone();
                                    move || {
                                        all_books
                                            .get()
                                            .into_iter()
                                            .find(|b| b.id == book_id)
                                            .map(|b| b.title)
                                    }
                                };
                                view! {
                                    <li>
                                        <div class="row">
                                            <Icon glyph=Glyph::Book />
                                            <div class="row-main">
                                                <div class="row-title">
                                                    <a href=href.clone()>
                                                        {move || {
                                                            title().unwrap_or_else(|| "Untitled book".to_string())
                                                        }}
                                                    </a>
                                                </div>
                                                <div class="row-meta">
                                                    <span class="id">{book_id.clone()}</span>
                                                </div>
                                            </div>
                                            {ordered
                                                .then(|| {
                                                    view! {
                                                        <div class="row-actions">
                                                            <button
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                aria-label="Move up"
                                                                disabled=i == 0
                                                                on:click=move |_| move_book(i, i.wrapping_sub(1))
                                                            >
                                                                <Icon glyph=Glyph::ArrowUp size=IconSize::Sm />
                                                            </button>
                                                            <button
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                aria-label="Move down"
                                                                disabled=last
                                                                on:click=move |_| move_book(i, i + 1)
                                                            >
                                                                <Icon glyph=Glyph::ArrowDown size=IconSize::Sm />
                                                            </button>
                                                        </div>
                                                    }
                                                })}
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view()}
                    </ol>
                </section>
            }
        })}
    }
}
