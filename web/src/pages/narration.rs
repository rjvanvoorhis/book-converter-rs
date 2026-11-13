use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::narration::{
    assign_voice, create_dict, delete_dict, get_casting, list_dicts, list_engines, list_voices,
    refresh_voices, replace_dict, unassign_voice, Casting, Dict, DictContent, Engine, Voice,
};
use crate::api::speakers::{list_speakers, Speaker};
use crate::components::{
    DictEntries, DictEntriesEditor, EmptyState, ErrorBanner, Glyph, Icon, IconSize, Tag,
};
use crate::sample::{play_voice_sample, sample_button};

#[component]
pub fn Narration() -> impl IntoView {
    let error = RwSignal::new(None::<String>);

    // Dicts
    let dicts = RwSignal::new(Vec::<Dict>::new());
    let reload_dicts = move || {
        spawn_local(async move {
            match list_dicts().await {
                Ok(d) => dicts.set(d),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload_dicts();

    let dict_name = RwSignal::new(String::new());
    let dict_is_ipa = RwSignal::new(false);
    let dict_entries = DictEntries::new();
    let editing_dict = RwSignal::new(None::<String>);

    let edit_dict = {
        let dict_entries = dict_entries.clone();
        move |d: Dict| {
            editing_dict.set(Some(d.id));
            dict_name.set(d.name);
            dict_is_ipa.set(matches!(d.content, DictContent::Ipa { .. }));
            let entries = match &d.content {
                DictContent::Respelling { entries } | DictContent::Ipa { entries } => entries,
            };
            dict_entries.set_from(entries);
        }
    };

    let save_dict = {
        let dict_entries = dict_entries.clone();
        move |_| {
            let name = dict_name.get();
            if name.is_empty() {
                return;
            }
            let entries = dict_entries.to_entries();
            let content = if dict_is_ipa.get() {
                DictContent::Ipa { entries }
            } else {
                DictContent::Respelling { entries }
            };
            let editing = editing_dict.get();
            let dict_entries = dict_entries.clone();
            spawn_local(async move {
                let result = match editing {
                    Some(id) => replace_dict(&id, &name, content).await,
                    None => create_dict(&name, content).await,
                };
                match result {
                    Ok(_) => {
                        editing_dict.set(None);
                        dict_name.set(String::new());
                        dict_entries.clear();
                        reload_dicts();
                    }
                    Err(e) => error.set(Some(e.to_string())),
                }
            });
        }
    };
    let remove_dict = move |id: String| {
        spawn_local(async move {
            if let Err(e) = delete_dict(&id).await {
                error.set(Some(e.to_string()));
            }
            reload_dicts();
        });
    };

    // Engines & voices
    let engines = RwSignal::new(Vec::<Engine>::new());
    let voices = RwSignal::new(Vec::<Voice>::new());
    let selected_engine = RwSignal::new(String::new());
    let reload_engines = move || {
        spawn_local(async move {
            match list_engines().await {
                Ok(e) => {
                    if selected_engine.get_untracked().is_empty() {
                        if let Some(first) = e.first() {
                            selected_engine.set(first.id.clone());
                        }
                    }
                    engines.set(e);
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload_engines();

    let reload_voices = move || {
        let engine = selected_engine.get();
        if engine.is_empty() {
            return;
        }
        spawn_local(async move {
            match list_voices(&engine).await {
                Ok(v) => voices.set(v),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    Effect::new(move |_| {
        selected_engine.track();
        reload_voices();
    });

    // Voice samples: `play_voice_sample` plays an existing sample directly
    // or queues a `generate_sample` job first. Reloading the voice list once
    // generation succeeds picks up the voice's new `sample` link, so the next
    // click plays it directly instead of re-queueing a job.
    let now_playing_sample = RwSignal::new(None::<String>);
    let sample_pending = RwSignal::new(None::<String>);
    let play_sample = move |voice: Voice| {
        play_voice_sample(
            selected_engine.get(),
            voice,
            now_playing_sample,
            sample_pending,
            error,
            reload_voices,
        );
    };

    let do_refresh_voices = move |_| {
        let engine = selected_engine.get();
        if engine.is_empty() {
            return;
        }
        spawn_local(async move {
            match refresh_voices(&engine).await {
                Ok(v) => voices.set(v),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    // Casting
    let casting = RwSignal::new(None::<Casting>);
    let reload_casting = move || {
        let engine = selected_engine.get();
        if engine.is_empty() {
            return;
        }
        spawn_local(async move {
            match get_casting(&engine).await {
                Ok(c) => casting.set(Some(c)),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    Effect::new(move |_| {
        selected_engine.track();
        reload_casting();
    });

    let speakers = RwSignal::new(Vec::<Speaker>::new());
    spawn_local(async move {
        match list_speakers().await {
            Ok(s) => speakers.set(s),
            Err(e) => error.set(Some(e.to_string())),
        }
    });

    let assign_speaker = RwSignal::new(String::new());
    let assign_voice_id = RwSignal::new(String::new());
    let do_assign = move |_| {
        let engine = selected_engine.get();
        let speaker = assign_speaker.get();
        let voice = assign_voice_id.get();
        if engine.is_empty() || speaker.is_empty() || voice.is_empty() {
            return;
        }
        spawn_local(async move {
            match assign_voice(&engine, &speaker, &voice).await {
                Ok(c) => {
                    casting.set(Some(c));
                    assign_speaker.set(String::new());
                    assign_voice_id.set(String::new());
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    let do_unassign = move |speaker: String| {
        let engine = selected_engine.get();
        spawn_local(async move {
            if let Err(e) = unassign_voice(&engine, &speaker).await {
                error.set(Some(e.to_string()));
            }
            reload_casting();
        });
    };

    view! {
        <div class="page-header">
            <div class="page-header-text">
                <h1>"Narration"</h1>
                <p>"How text becomes speech: pronunciation, voices, and who speaks which lines."</p>
            </div>
        </div>
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}

        <section class="panel">
            <h2>"Pronunciation dictionaries"</h2>
            <p class="hint">
                "Applied in order at generation time; a later dictionary overrides an earlier one."
            </p>
            <div class="inline-form">
                <input type="text" placeholder="Dictionary name" bind:value=dict_name />
            </div>
            <DictEntriesEditor entries=dict_entries is_ipa=dict_is_ipa />
            <button class="btn btn-primary" on:click=save_dict>
                {move || {
                    if editing_dict.get().is_some() { "Save changes" } else { "Create dictionary" }
                }}
            </button>

            <Show when=move || dicts.get().is_empty()>
                <EmptyState
                    glyph=Glyph::Waveform
                    title="No pronunciation dictionaries"
                    body="Add one to correct how the engine says proper nouns and invented words."
                />
            </Show>
            <ul class="list">
                {move || {
                    dicts
                        .get()
                        .into_iter()
                        .map(|d| {
                            let (kind, count) = match &d.content {
                                DictContent::Respelling { entries } => {
                                    ("respelling", entries.len())
                                }
                                DictContent::Ipa { entries } => ("ipa", entries.len()),
                            };
                            let id = d.id.clone();
                            let for_edit = d.clone();
                            let edit_dict = edit_dict.clone();
                            view! {
                                <li>
                                    <div class="row">
                                        <div class="row-main">
                                            <div class="row-title">{d.name.clone()}</div>
                                            <div class="row-meta">
                                                <Tag label=kind />
                                                <span class="meta-sep"></span>
                                                <span class="numeric">
                                                    {format!("{count} entries")}
                                                </span>
                                            </div>
                                        </div>
                                        <div class="row-actions">
                                            <button
                                                class="btn btn-ghost btn-icon btn-sm"
                                                aria-label="Edit dictionary"
                                                on:click=move |_| edit_dict(for_edit.clone())
                                            >
                                                <Icon glyph=Glyph::Edit size=IconSize::Sm />
                                            </button>
                                            <button
                                                class="btn btn-danger btn-icon btn-sm"
                                                aria-label="Delete dictionary"
                                                on:click=move |_| remove_dict(id.clone())
                                            >
                                                <Icon glyph=Glyph::Trash size=IconSize::Sm />
                                            </button>
                                        </div>
                                    </div>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </section>

        <section class="panel">
            <div class="panel-header">
                <h2>"Engines & voices"</h2>
                <button class="btn btn-sm" on:click=do_refresh_voices>
                    <Icon glyph=Glyph::Refresh size=IconSize::Sm />
                    "Refresh from engine"
                </button>
            </div>
            <label>
                "Engine"
                <select on:change=move |ev| selected_engine.set(event_target_value(&ev))>
                    {move || {
                        engines
                            .get()
                            .into_iter()
                            .map(|e| {
                                let selected = e.id == selected_engine.get();
                                view! {
                                    <option value=e.id.clone() selected=selected>
                                        {e.id.clone()}
                                    </option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
            </label>

            <div class="player-bar">
                <span class="player-label">"Sample"</span>
                <audio controls autoplay src=move || now_playing_sample.get()></audio>
            </div>

            <Show when=move || voices.get().is_empty()>
                <EmptyState
                    glyph=Glyph::Waveform
                    title="No voices loaded"
                    body="Refresh from the engine to pull its current voice list."
                />
            </Show>
            <ul class="list">
                {move || {
                    voices
                        .get()
                        .into_iter()
                        .map(|v| {
                            // One clone per reactive closure: each captures the
                            // `Voice` by move, so a single shared closure would
                            // not be `Copy` and could only be used once.
                            let for_click = v.clone();
                            let for_label = v.clone();
                            let for_disabled = v.clone();
                            let for_icon = v.clone();
                            let pending = move || sample_pending.get();
                            view! {
                                <li>
                                    <div class="row">
                                        <div class="row-main">
                                            <div class="row-title">{v.id.clone()}</div>
                                        </div>
                                        <div class="row-actions">
                                            <button
                                                class="btn btn-icon btn-sm"
                                                aria-label=move || {
                                                    sample_button(&for_label, pending().as_deref())
                                                        .label
                                                }
                                                disabled=move || {
                                                    sample_button(&for_disabled, pending().as_deref())
                                                        .pending
                                                }
                                                on:click=move |_| play_sample(for_click.clone())
                                            >
                                                {move || {
                                                    let glyph = sample_button(
                                                            &for_icon,
                                                            pending().as_deref(),
                                                        )
                                                        .glyph;
                                                    view! { <Icon glyph=glyph size=IconSize::Sm /> }
                                                }}
                                            </button>
                                        </div>
                                    </div>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </section>

        <section class="panel">
            <h2>"Casting"</h2>
            <p class="hint">
                "Which voice speaks each detected character. Anyone left uncast falls back to the narrator."
            </p>
            <div class="inline-form">
                <select on:change=move |ev| assign_speaker.set(event_target_value(&ev))>
                    <option value="">"Select a speaker…"</option>
                    {move || {
                        speakers
                            .get()
                            .into_iter()
                            .map(|s| {
                                let is_selected = s.id == assign_speaker.get();
                                view! {
                                    <option value=s.id.clone() selected=is_selected>
                                        {s.name.clone()}
                                    </option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
                <select on:change=move |ev| assign_voice_id.set(event_target_value(&ev))>
                    <option value="">"Select a voice…"</option>
                    {move || {
                        voices
                            .get()
                            .into_iter()
                            .map(|v| {
                                let is_selected = v.id == assign_voice_id.get();
                                view! {
                                    <option value=v.id.clone() selected=is_selected>
                                        {v.id.clone()}
                                    </option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
                <button class="btn btn-primary" on:click=do_assign>
                    "Assign"
                </button>
            </div>

            <Show when=move || {
                casting.get().map(|c| c.assignments.is_empty()).unwrap_or(true)
            }>
                <EmptyState
                    glyph=Glyph::Users
                    title="Nobody is cast yet"
                    body="Assign a voice to a detected speaker, or generate narrator-only."
                />
            </Show>
            <ul class="list">
                {move || {
                    casting
                        .get()
                        .map(|c| c.assignments)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|a| {
                            let speaker = a.speaker.clone();
                            view! {
                                <li>
                                    <div class="row">
                                        <Icon glyph=Glyph::Users size=IconSize::Sm />
                                        <div class="row-main">
                                            <div class="row-title">
                                                {a.speaker.clone()}
                                                <Icon
                                                    glyph=Glyph::ArrowRight
                                                    size=IconSize::Sm
                                                />
                                                {a.voice.clone()}
                                            </div>
                                        </div>
                                        <div class="row-actions">
                                            <button
                                                class="btn btn-ghost btn-sm"
                                                on:click=move |_| do_unassign(speaker.clone())
                                            >
                                                "Unassign"
                                            </button>
                                        </div>
                                    </div>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </section>
    }
}
