use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::speakers::{
    add_alias, create_speaker, list_speakers, merge_speakers, rename_speaker, Speaker,
};
use crate::components::{EmptyState, ErrorBanner, Glyph, Icon, IconSize};

#[component]
pub fn Speakers() -> impl IntoView {
    let speakers = RwSignal::new(Vec::<Speaker>::new());
    let error = RwSignal::new(None::<String>);

    let reload = move || {
        spawn_local(async move {
            match list_speakers().await {
                Ok(s) => speakers.set(s),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload();

    let new_name = RwSignal::new(String::new());
    let create = move |_| {
        let name = new_name.get();
        if name.is_empty() {
            return;
        }
        spawn_local(async move {
            match create_speaker(&name).await {
                Ok(_) => {
                    new_name.set(String::new());
                    reload();
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    view! {
        <div class="page-header">
            <div class="page-header-text">
                <h1>"Speakers"</h1>
                <p>
                    "Everyone who speaks across your library. Speakers are global, so merging or renaming one updates every book that references it."
                </p>
            </div>
        </div>
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}

        <section class="panel">
            <h2>"Register a speaker"</h2>
            <div class="inline-form">
                <input type="text" placeholder="New speaker name" bind:value=new_name />
                <button class="btn btn-primary" on:click=create>
                    <Icon glyph=Glyph::Plus size=IconSize::Sm />
                    "Register"
                </button>
            </div>
        </section>

        <section class="panel">
            <h2>"All speakers"</h2>
            <Show when=move || speakers.get().is_empty()>
                <EmptyState
                    glyph=Glyph::Users
                    title="No speakers yet"
                    body="Run speaker attribution on a book, or register one by hand above."
                />
            </Show>
            <ul class="list">
                {move || speakers.get().into_iter().map(|s| {
                    let id = s.id.clone();
                    let rename_input = RwSignal::new(s.name.clone());
                    let alias_input = RwSignal::new(String::new());
                    let merge_input = RwSignal::new(String::new());
                    let rename = {
                        let id = id.clone();
                        move |_| {
                            let id = id.clone();
                            let name = rename_input.get();
                            if name.is_empty() { return; }
                            spawn_local(async move {
                                if let Err(e) = rename_speaker(&id, &name).await {
                                    error.set(Some(e.to_string()));
                                }
                                reload();
                            });
                        }
                    };
                    let add = {
                        let id = id.clone();
                        move |_| {
                            let id = id.clone();
                            let alias = alias_input.get();
                            if alias.is_empty() { return; }
                            spawn_local(async move {
                                if let Err(e) = add_alias(&id, &alias).await {
                                    error.set(Some(e.to_string()));
                                }
                                alias_input.set(String::new());
                                reload();
                            });
                        }
                    };
                    let merge = {
                        let id = id.clone();
                        move |_| {
                            let primary = id.clone();
                            let duplicate = merge_input.get();
                            if duplicate.is_empty() { return; }
                            spawn_local(async move {
                                if let Err(e) = merge_speakers(&primary, &duplicate).await {
                                    error.set(Some(e.to_string()));
                                }
                                merge_input.set(String::new());
                                reload();
                            });
                        }
                    };
                    view! {
                        <li class="speaker-row">
                            <div class="row">
                                <Icon glyph=Glyph::Users />
                                <div class="row-main">
                                    <div class="row-title">{s.name.clone()}</div>
                                    <div class="row-meta">
                                        {if s.aliases.is_empty() {
                                            view! { <span class="hint">"No aliases"</span> }.into_any()
                                        } else {
                                            view! {
                                                <span>{format!("aka {}", s.aliases.join(", "))}</span>
                                            }
                                                .into_any()
                                        }}
                                    </div>
                                </div>
                            </div>

                            <div class="inline-form">
                                <input type="text" bind:value=rename_input />
                                <button class="btn btn-sm" on:click=rename>
                                    <Icon glyph=Glyph::Edit size=IconSize::Sm />
                                    "Rename"
                                </button>
                            </div>
                            <div class="inline-form">
                                <input type="text" placeholder="alias" bind:value=alias_input />
                                <button class="btn btn-sm" on:click=add>
                                    <Icon glyph=Glyph::Plus size=IconSize::Sm />
                                    "Add alias"
                                </button>
                            </div>
                            <div class="inline-form">
                                <select on:change=move |ev| merge_input.set(event_target_value(&ev))>
                                    <option value="">"Select a duplicate to merge in…"</option>
                                    {
                                        let id = id.clone();
                                        move || {
                                            speakers
                                                .get()
                                                .into_iter()
                                                .filter(|other| other.id != id)
                                                .map(|other| {
                                                    let is_selected = other.id == merge_input.get();
                                                    view! {
                                                        <option
                                                            value=other.id.clone()
                                                            selected=is_selected
                                                        >
                                                            {other.name.clone()}
                                                        </option>
                                                    }
                                                })
                                                .collect_view()
                                        }
                                    }
                                </select>
                                <button class="btn btn-sm" on:click=merge>
                                    <Icon glyph=Glyph::Merge size=IconSize::Sm />
                                    "Merge in"
                                </button>
                            </div>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </section>
    }
}
