//! The living style guide at `/styleguide`.
//!
//! Renders every token, icon, and component in every state it supports, in
//! both themes. It exists because a written guide drifts the moment someone
//! changes `style.css` without reading it: this page breaks visibly instead.
//!
//! Two conventions apply only here and nowhere else in the app:
//!
//! - Inline `style=` is used to paint token swatches and demonstrate the
//!   spacing scale. That is the page's subject matter, so it has to reference
//!   raw `var(--*)` values directly.
//! - Controls are inert. Nothing on this page calls the API; the buttons and
//!   inputs exist to show appearance and state, not behavior.
//!
//! The prose rules live in `docs/ui-styleguide.md`. Keep the two in step:
//! anything added to `style.css` or `components/` should show up here.

use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::components::{
    Alert, Badge, DictEntries, DictEntriesEditor, EmptyState, ErrorBanner, Glyph, Icon, IconSize,
    ProgressBar, Tag, Tone,
};

/// Sets `data-theme` on `<html>` so both palettes can be checked without
/// touching OS settings. `None` clears the attribute and hands control back
/// to `prefers-color-scheme`.
fn apply_theme(theme: Option<&str>) {
    let Some(root) = document().document_element() else {
        return;
    };
    match theme {
        Some(value) => {
            let _ = root.set_attribute("data-theme", value);
        }
        None => {
            let _ = root.remove_attribute("data-theme");
        }
    }
}

#[component]
pub fn Styleguide() -> impl IntoView {
    let forced = RwSignal::new(None::<&'static str>);
    let set_theme = move |value: Option<&'static str>| {
        forced.set(value);
        apply_theme(value);
    };

    view! {
        <div class="page-header">
            <div class="page-header-text">
                <h1>"Style guide"</h1>
                <p>
                    "Every token, icon, and component this UI has, in every state. "
                    "Rules and rationale live in "
                    <code>"docs/ui-styleguide.md"</code>
                    "."
                </p>
            </div>
            <div class="page-actions">
                <div class="btn-group">
                    <button
                        class="btn btn-sm"
                        class:btn-primary=move || forced.get().is_none()
                        on:click=move |_| set_theme(None)
                    >
                        "System"
                    </button>
                    <button
                        class="btn btn-sm"
                        class:btn-primary=move || forced.get() == Some("light")
                        on:click=move |_| set_theme(Some("light"))
                    >
                        "Light"
                    </button>
                    <button
                        class="btn btn-sm"
                        class:btn-primary=move || forced.get() == Some("dark")
                        on:click=move |_| set_theme(Some("dark"))
                    >
                        "Dark"
                    </button>
                </div>
            </div>
        </div>

        <Palette />
        <TypeScale />
        <SpacingScale />
        <IconCatalog />
        <Buttons />
        <FormControls />
        <DictEditorDemo />
        <Badges />
        <StatusVocabulary />
        <Progress />
        <Alerts />
        <DataTable />
        <ResourceList />
        <Empties />
        <TabsDemo />
        <ReadingZones />
    }
}

/// One color swatch plus its token name and intended use.
#[component]
fn Swatch(
    token: &'static str,
    use_for: &'static str,
    #[prop(optional)] bordered: bool,
) -> impl IntoView {
    let style = if bordered {
        format!("background: var({token}); border: 1px solid var(--rule-strong)")
    } else {
        format!("background: var({token})")
    };
    view! {
        <div class="sg-swatch">
            <div class="sg-chip" style=style></div>
            <code>{token}</code>
            <span class="hint">{use_for}</span>
        </div>
    }
}

#[component]
fn Palette() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Color"</h2>
            <p class="hint">
                "Warm paper neutrals with an oxblood accent. Every text pair below meets "
                "WCAG AA (4.5:1); every control border meets 3:1. Dark mode redefines these "
                "token values and nothing else."
            </p>

            <h3 class="sg-group">"Surfaces"</h3>
            <div class="sg-swatches">
                <Swatch token="--paper" use_for="App background" bordered=true />
                <Swatch token="--surface" use_for="Panels, controls" bordered=true />
                <Swatch token="--sunken" use_for="Inset wells, reading blocks" bordered=true />
            </div>

            <h3 class="sg-group">"Text"</h3>
            <div class="sg-swatches">
                <Swatch token="--ink" use_for="Primary" />
                <Swatch token="--ink-muted" use_for="Secondary, meta" />
                <Swatch token="--ink-subtle" use_for="Tertiary, placeholder" />
            </div>

            <h3 class="sg-group">"Lines"</h3>
            <div class="sg-swatches">
                <Swatch token="--rule" use_for="Hairline dividers" />
                <Swatch token="--rule-strong" use_for="Emphasized dividers" />
                <Swatch token="--border-control" use_for="Input and button borders" />
            </div>

            <h3 class="sg-group">"Accent"</h3>
            <div class="sg-swatches">
                <Swatch token="--accent" use_for="Links, active nav" />
                <Swatch token="--accent-solid" use_for="Primary button fill" />
                <Swatch token="--accent-soft" use_for="Accent-tinted background" bordered=true />
            </div>

            <h3 class="sg-group">"Status"</h3>
            <div class="sg-swatches">
                <Swatch token="--success" use_for="Succeeded, clean" />
                <Swatch token="--info" use_for="Running, informational" />
                <Swatch token="--warning" use_for="Needs a human, stale" />
                <Swatch token="--danger" use_for="Failed, destructive" />
            </div>
        </section>
    }
}

#[component]
fn TypeScale() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Type"</h2>
            <p class="hint">
                "Serif in reading zones, sans in control zones, mono for opaque ids. "
                "The serif is a system stack, so it ships no font files and never blocks render."
            </p>

            <div class="stack">
                <div>
                    <div class="label-caps">"--text-xl / serif / page title"</div>
                    <h1>"The Fellowship of the Ring"</h1>
                </div>
                <div>
                    <div class="label-caps">"--text-lg / serif / panel heading"</div>
                    <h2>"Cast & generate audiobook"</h2>
                </div>
                <div>
                    <div class="label-caps">"--text-md / serif / reading text"</div>
                    <p class="sg-reading">
                        "When Mr. Bilbo Baggins of Bag End announced that he would shortly be "
                        "celebrating his eleventy-first birthday, there was much talk and "
                        "excitement in Hobbiton."
                    </p>
                </div>
                <div>
                    <div class="label-caps">"--text-base / sans / UI body and controls"</div>
                    <p>"Optional — only needed to cast different voices per character."</p>
                </div>
                <div>
                    <div class="label-caps">"--text-sm / sans / hint and meta"</div>
                    <p class="hint">"Click a chapter to review its extracted text."</p>
                </div>
                <div>
                    <div class="label-caps">"--text-xs / sans / micro label (this line)"</div>
                    <p class="numeric">"Tabular numerals: 1,048 · 00:14:07 · 34/120"</p>
                </div>
                <div>
                    <div class="label-caps">"mono / opaque id"</div>
                    <p class="id">"9fc39782-aad4-4233-b0d6-92f7b790fd37"</p>
                </div>
            </div>
        </section>
    }
}

#[component]
fn SpacingScale() -> impl IntoView {
    let steps = [
        ("--space-1", "4px", "Icon-to-label, badge internals"),
        ("--space-2", "8px", "Controls in a row, list gaps"),
        ("--space-3", "12px", "Table cells, row internals"),
        ("--space-4", "16px", "Between fields"),
        ("--space-5", "24px", "Panel padding, between panels"),
        ("--space-6", "32px", "Page padding"),
        ("--space-7", "48px", "Page bottom gutter"),
    ];
    view! {
        <section class="panel">
            <h2>"Spacing"</h2>
            <p class="hint">
                "A 4px scale. These seven values are the only legal gaps — no ad-hoc "
                <code>"0.35rem"</code>
                "."
            </p>
            <div class="stack-tight">
                {steps
                    .into_iter()
                    .map(|(token, px, use_for)| {
                        view! {
                            <div class="sg-space-row">
                                <code class="sg-space-token">{token}</code>
                                <span class="sg-space-px numeric">{px}</span>
                                <span
                                    class="sg-space-bar"
                                    style=format!("width: var({token})")
                                ></span>
                                <span class="hint">{use_for}</span>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        </section>
    }
}

#[component]
fn IconCatalog() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Icons"</h2>
            <p class="hint">
                "The complete set — "
                {Glyph::ALL.len()}
                " glyphs, vendored as inline SVG on a 24x24 grid. A glyph that isn't here is a "
                "compile error, not a blank square. Sizes: "
                <code>"Sm"</code>
                " 16px with small text, "
                <code>"Md"</code>
                " 20px default, "
                <code>"Lg"</code>
                " 24px in empty states."
            </p>
            <div class="sg-icons">
                {Glyph::ALL
                    .iter()
                    .map(|&glyph| {
                        view! {
                            <div class="sg-icon">
                                <Icon glyph=glyph size=IconSize::Lg />
                                <code>{glyph.name()}</code>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        </section>
    }
}

#[component]
fn Buttons() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Buttons"</h2>
            <p class="hint">
                "At most one "
                <code>"btn-primary"</code>
                " per screen or form — it marks the affirmative action, so two of them means "
                "neither is primary. Destructive actions are outlined until hover, never a "
                "standing red block."
            </p>

            <h3 class="sg-group">"Variants"</h3>
            <div class="cluster">
                <button class="btn btn-primary">"Generate audiobook"</button>
                <button class="btn">"Rename"</button>
                <button class="btn btn-ghost">"Cancel"</button>
                <button class="btn btn-danger">
                    <Icon glyph=Glyph::Trash size=IconSize::Sm />
                    "Delete"
                </button>
            </div>

            <h3 class="sg-group">"With icons"</h3>
            <div class="cluster">
                <button class="btn btn-primary">
                    <Icon glyph=Glyph::Plus size=IconSize::Sm />
                    "New audiobook"
                </button>
                <button class="btn">
                    <Icon glyph=Glyph::Refresh size=IconSize::Sm />
                    "Refresh voices"
                </button>
                <button class="btn">
                    "Review speakers"
                    <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                </button>
            </div>

            <h3 class="sg-group">"Sizes and icon-only"</h3>
            <p class="hint">
                "An icon-only button must carry "
                <code>"aria-label"</code>
                " — the glyph is its entire accessible name."
            </p>
            <div class="cluster">
                <button class="btn">"Default (36px)"</button>
                <button class="btn btn-sm">"Small (30px)"</button>
                <button class="btn btn-icon" aria-label="Play clip">
                    <Icon glyph=Glyph::Play />
                </button>
                <button class="btn btn-icon btn-sm" aria-label="Play clip">
                    <Icon glyph=Glyph::Play size=IconSize::Sm />
                </button>
                <button class="btn btn-ghost btn-icon btn-sm" aria-label="Move up">
                    <Icon glyph=Glyph::ArrowUp size=IconSize::Sm />
                </button>
                <button class="btn btn-ghost btn-icon btn-sm" aria-label="Move down">
                    <Icon glyph=Glyph::ArrowDown size=IconSize::Sm />
                </button>
            </div>

            <h3 class="sg-group">"Disabled and pending"</h3>
            <p class="hint">
                "A control that triggered a request stays disabled with a spinner and a "
                "present-tense label, so the same click can't be sent twice."
            </p>
            <div class="cluster">
                <button class="btn btn-primary" disabled=true>"Generate audiobook"</button>
                <button class="btn" disabled=true>
                    <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                    "Generating…"
                </button>
                <button class="btn btn-danger" disabled=true>"Deleting…"</button>
            </div>
        </section>
    }
}

#[component]
fn FormControls() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Form controls"</h2>
            <p class="hint">
                "Every control shares one border, radius, and 36px height, so a row of mixed "
                "inputs and buttons lines up without per-page nudging."
            </p>

            <label>
                "Narrator voice"
                <select>
                    <option>"Select a voice…"</option>
                    <option>"af_heart"</option>
                </select>
                <span class="field-hint">
                    "Used for all narration, and for any character left uncast."
                </span>
            </label>

            <label>
                "Series name"
                <input type="text" placeholder="e.g. The Lord of the Rings" />
            </label>

            <label>
                "Pronunciation entries"
                <textarea placeholder="term=value, one per line"></textarea>
            </label>

            <label>
                "EPUB file"
                <input type="file" />
            </label>

            <label>
                "Disabled"
                <input type="text" value="Not editable" disabled=true />
            </label>

            <fieldset>
                <legend>"Pronunciation dicts"</legend>
                <label class="checkbox-row">
                    <input type="checkbox" checked=true />
                    "Proper nouns"
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" />
                    "Elvish (IPA)"
                </label>
            </fieldset>

            <h3 class="sg-group">"Inline row"</h3>
            <p class="hint">
                <code>".inline-form"</code>
                " for controls that act together."
            </p>
            <div class="inline-form">
                <input type="text" placeholder="alias" />
                <button class="btn">
                    <Icon glyph=Glyph::Plus size=IconSize::Sm />
                    "Add alias"
                </button>
            </div>

            <h3 class="sg-group">"Stacked disclosure form"</h3>
            <p class="hint">
                <code>".stacked-form"</code>
                " for a form revealed by a button — replaces the inline "
                <code>"style=\"flex-direction: column\""</code>
                " this app used to carry."
            </p>
            <div class="stacked-form">
                <label>
                    "Source type"
                    <select>
                        <option>"epub"</option>
                        <option>"folder of text files"</option>
                    </select>
                </label>
                <label>
                    "EPUB file"
                    <input type="file" />
                </label>
                <button class="btn btn-primary">"Start extraction"</button>
            </div>
        </section>
    }
}

#[component]
fn DictEditorDemo() -> impl IntoView {
    let entries = DictEntries::new();
    entries.set_from(&BTreeMap::from([(
        "Ruby".to_string(),
        "ROO-by".to_string(),
    )]));
    let is_ipa = RwSignal::new(false);

    view! {
        <section class="panel">
            <h2>"Dict editor"</h2>
            <p class="hint">
                "Term/pronunciation row pairs, keyed by a stable row id so typing never re-renders "
                "a row mid-keystroke (a content-keyed "
                <code>"<For>"</code>
                " would drop focus after one character). A "
                <code>".segmented"</code>
                " control — not tabs, since it picks a value rather than switching sibling views — "
                "chooses Respelling vs. IPA; IPA mode reveals a palette of symbols a keyboard "
                "doesn't have, which only ever carries characters the server's "
                <code>"is_ipa_char"</code>
                " already accepts."
            </p>
            <DictEntriesEditor entries=entries is_ipa=is_ipa />
        </section>
    }
}

#[component]
fn Badges() -> impl IntoView {
    // Driven off `Tone` itself so a new tone shows up here without an edit.
    let tones = [
        (
            Tone::Neutral,
            Glyph::Clock,
            "Queued",
            "No judgement: queued, not yet run, unreviewed",
        ),
        (
            Tone::Info,
            Glyph::Spinner,
            "Running",
            "In flight, or informational",
        ),
        (
            Tone::Success,
            Glyph::Check,
            "Succeeded",
            "The good terminal state",
        ),
        (
            Tone::Warning,
            Glyph::Warning,
            "Stale",
            "Needs a human, but nothing is broken",
        ),
        (
            Tone::Danger,
            Glyph::Close,
            "Failed",
            "Actually failed, or irreversible",
        ),
    ];

    view! {
        <section class="panel">
            <h2>"Badges and tags"</h2>
            <p class="hint">
                "A badge is state and is toned by meaning. A tag is a neutral qualifier — if it "
                "needs a color it is state, so it is a badge instead."
            </p>

            <h3 class="sg-group">"Tones"</h3>
            <div class="stack-tight">
                {tones
                    .into_iter()
                    .map(|(tone, glyph, label, meaning)| {
                        view! {
                            <div class="sg-tone-row">
                                <span class="sg-tone-badge">
                                    <Badge tone=tone label=label glyph=glyph />
                                </span>
                                <code class="sg-tone-name">{tone.name()}</code>
                                <span class="hint">{meaning}</span>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>

            <h3 class="sg-group">"Without glyphs"</h3>
            <div class="cluster">
                <Badge tone=Tone::Neutral label="Not analyzed" />
                <Badge tone=Tone::Success label="Nothing flagged" />
                <Badge tone=Tone::Warning label="3 flagged" />
            </div>

            <h3 class="sg-group">"Tags"</h3>
            <div class="cluster">
                <Tag label="ordered" />
                <Tag label="epub" />
                <Tag label="ipa" />
                <Tag label="respelling" />
            </div>
        </section>
    }
}

#[component]
fn StatusVocabulary() -> impl IntoView {
    let rows = [
        ("Job", "Queued", "Neutral", "Clock", "Queued"),
        (
            "Job",
            "Running",
            "Info",
            "Spinner",
            "Running + progress bar",
        ),
        ("Job", "Succeeded", "Success", "Check", "Succeeded"),
        (
            "Job",
            "Failed",
            "Danger",
            "Close",
            "Failed (reason in meta)",
        ),
        ("Job", "Cancelled", "Neutral", "Close", "Cancelled"),
        ("Review", "Ok", "Success", "Check", "Ok"),
        ("Review", "Flagged", "Warning", "Flag", "Flagged"),
        ("Review", "Fixed", "Info", "Check", "Fixed"),
        ("Review", "absent", "—", "—", "no badge (unreviewed)"),
        ("Analysis", "none", "Neutral", "—", "Not analyzed"),
        (
            "Analysis",
            "no findings",
            "Success",
            "Check",
            "Nothing flagged",
        ),
        ("Analysis", "findings", "Warning", "Warning", "N flagged"),
        ("Analysis", "revision moved", "Warning", "Warning", "Stale"),
        ("Finalized", "current", "Success", "Check", "Finalized"),
        ("Finalized", "revision moved", "Warning", "Warning", "Stale"),
        ("Finalized", "absent", "Neutral", "—", "Not finalized"),
        ("Voice sample", "rendered", "—", "Play", "icon-only button"),
        (
            "Voice sample",
            "not rendered",
            "Warning",
            "Warning",
            "icon-only button",
        ),
    ];
    view! {
        <section class="panel">
            <h2>"Status vocabulary"</h2>
            <p class="hint">
                "The fixed mapping from a domain condition to a tone, glyph, and label. "
                "It is decided here, once, so the same condition never looks different on two "
                "screens. Add a row before inventing a status."
            </p>
            <div class="table-wrap">
                <table>
                    <thead>
                        <tr>
                            <th>"Concept"</th>
                            <th>"Condition"</th>
                            <th>"Tone"</th>
                            <th>"Glyph"</th>
                            <th>"Label"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {rows
                            .into_iter()
                            .map(|(concept, condition, tone, glyph, label)| {
                                view! {
                                    <tr>
                                        <td>{concept}</td>
                                        <td><code>{condition}</code></td>
                                        <td>{tone}</td>
                                        <td>{glyph}</td>
                                        <td>{label}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
            </div>
        </section>
    }
}

#[component]
fn Progress() -> impl IntoView {
    let done = RwSignal::new(34_u32);
    let total = RwSignal::new(120_u32);
    let zero = RwSignal::new(0_u32);
    let complete = RwSignal::new(120_u32);

    view! {
        <section class="panel">
            <h2>"Progress"</h2>
            <p class="hint">
                "Jobs report "
                <code>"{completed, total}"</code>
                ". A job that has just started reports "
                <code>"total == 0"</code>
                " while the worker preflights and segments — that renders as an indeterminate "
                "bar, because \"0/0\" reads as stalled."
            </p>

            <div class="label-caps">"Determinate"</div>
            <ProgressBar completed=done total=total label="Rendering segments" />

            <div class="label-caps">"Indeterminate (total == 0)"</div>
            <ProgressBar completed=zero total=zero label="Preparing" />

            <div class="label-caps">"Complete"</div>
            <ProgressBar completed=complete total=total label="Rendering segments" />
        </section>
    }
}

#[component]
fn Alerts() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Alerts"</h2>
            <p class="hint">
                "An alert appears because something happened and leaves when the condition "
                "does. Standing explanatory copy is a "
                <code>".hint"</code>
                "; the state of a row is a badge."
            </p>
            <ErrorBanner message="Failed to reach the TTS engine at http://localhost:8000." />
            <Alert
                tone=Tone::Warning
                title="Finalized audio is stale"
                message="A segment changed after this m4b was built. Finalize again to pick it up."
            />
            <Alert tone=Tone::Success message="Pronunciation dictionary saved." />
            <Alert
                tone=Tone::Info
                message="Casting by speaker needs attribution. This book has none, so it will be narrated by one voice."
            />
        </section>
    }
}

#[component]
fn DataTable() -> impl IntoView {
    let running_done = RwSignal::new(34_u32);
    let running_total = RwSignal::new(120_u32);
    view! {
        <section class="panel">
            <h2>"Data table"</h2>
            <p class="hint">
                "A control zone: sans, compact, tabular numerals, uppercase micro headers. "
                "Numbers right-align via "
                <code>".col-numeric"</code>
                "; trailing actions use "
                <code>".col-actions"</code>
                ". Wrap every table in "
                <code>".table-wrap"</code>
                " so it scrolls itself instead of the page."
            </p>
            <div class="table-wrap">
                <table>
                    <thead>
                        <tr>
                            <th>"Kind"</th>
                            <th>"Status"</th>
                            <th class="col-numeric">"Segments"</th>
                            <th>"Result"</th>
                            <th class="col-actions"></th>
                        </tr>
                    </thead>
                    <tbody>
                        <tr>
                            <td>"generate_audiobook"</td>
                            <td>
                                <Badge tone=Tone::Info label="Running" glyph=Glyph::Spinner />
                            </td>
                            <td class="col-numeric">"34/120"</td>
                            <td>"—"</td>
                            <td class="col-actions">
                                <button class="btn btn-ghost btn-sm">"Cancel"</button>
                            </td>
                        </tr>
                        <tr>
                            <td>"extract_book"</td>
                            <td>
                                <Badge tone=Tone::Success label="Succeeded" glyph=Glyph::Check />
                            </td>
                            <td class="col-numeric">"19"</td>
                            <td><a href="#">"View book"</a></td>
                            <td class="col-actions"></td>
                        </tr>
                        <tr>
                            <td>"analyze_segments"</td>
                            <td>
                                <Badge tone=Tone::Danger label="Failed" glyph=Glyph::Close />
                            </td>
                            <td class="col-numeric">"7/120"</td>
                            <td>"—"</td>
                            <td class="col-actions"></td>
                        </tr>
                        <tr>
                            <td>"finalize_audiobook"</td>
                            <td>
                                <Badge tone=Tone::Neutral label="Queued" glyph=Glyph::Clock />
                            </td>
                            <td class="col-numeric">"—"</td>
                            <td>"—"</td>
                            <td class="col-actions">
                                <button class="btn btn-ghost btn-sm">"Cancel"</button>
                            </td>
                        </tr>
                    </tbody>
                </table>
            </div>
            <div class="label-caps sg-group">"Inline progress in a row"</div>
            <ProgressBar
                completed=running_done
                total=running_total
                label="Rendering segments"
            />
        </section>
    }
}

#[component]
fn ResourceList() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Resource list"</h2>
            <p class="hint">
                "One resource per row: leading glyph, title, a meta line, trailing actions. "
                "Meta items are separated by "
                <code>".meta-sep"</code>
                " rather than a literal character typed into the markup."
            </p>
            <ul class="list">
                <li>
                    <div class="row">
                        <Icon glyph=Glyph::Book />
                        <div class="row-main">
                            <div class="row-title">
                                <a href="#">"The Fellowship of the Ring"</a>
                            </div>
                            <div class="row-meta">
                                <span>"J.R.R. Tolkien"</span>
                                <span class="meta-sep"></span>
                                <span>"19 chapters"</span>
                                <span class="meta-sep"></span>
                                <Tag label="epub" />
                            </div>
                        </div>
                        <div class="row-actions">
                            <Badge tone=Tone::Success label="Finalized" glyph=Glyph::Check />
                            <button class="btn btn-ghost btn-icon btn-sm" aria-label="Download m4b">
                                <Icon glyph=Glyph::Download size=IconSize::Sm />
                            </button>
                        </div>
                    </div>
                </li>
                <li>
                    <div class="row">
                        <Icon glyph=Glyph::Book />
                        <div class="row-main">
                            <div class="row-title"><a href="#">"The Two Towers"</a></div>
                            <div class="row-meta">
                                <span>"pockettts"</span>
                                <span class="meta-sep"></span>
                                <span class="numeric">"revision 2"</span>
                                <span class="meta-sep"></span>
                                <span>"3 segments flagged"</span>
                            </div>
                        </div>
                        <div class="row-actions">
                            <Badge tone=Tone::Warning label="Stale" glyph=Glyph::Warning />
                            <button class="btn btn-danger btn-sm">"Delete"</button>
                        </div>
                    </div>
                </li>
                <li>
                    <div class="row">
                        <Icon glyph=Glyph::Users />
                        <div class="row-main">
                            <div class="row-title">"Gandalf"</div>
                            <div class="row-meta">
                                <span>"aka Mithrandir, Grey Pilgrim"</span>
                            </div>
                        </div>
                        <div class="row-actions">
                            <button class="btn btn-ghost btn-icon btn-sm" aria-label="Edit speaker">
                                <Icon glyph=Glyph::Edit size=IconSize::Sm />
                            </button>
                            <button
                                class="btn btn-ghost btn-icon btn-sm"
                                aria-label="Merge duplicate into this speaker"
                            >
                                <Icon glyph=Glyph::Merge size=IconSize::Sm />
                            </button>
                        </div>
                    </div>
                </li>
            </ul>
        </section>
    }
}

#[component]
fn Empties() -> impl IntoView {
    view! {
        <section class="panel">
            <h2>"Empty states"</h2>
            <p class="hint">
                "A collection with no rows says so. A blank list is indistinguishable from one "
                "that failed to load."
            </p>
            <EmptyState
                glyph=Glyph::Book
                title="No books yet"
                body="Add an epub or a folder of text files to extract your first book."
            >
                <button class="btn btn-primary">
                    <Icon glyph=Glyph::Plus size=IconSize::Sm />
                    "New audiobook"
                </button>
            </EmptyState>
            <EmptyState
                glyph=Glyph::Users
                title="No speakers detected"
                body="Run speaker attribution on a book to populate this list."
            />
        </section>
    }
}

#[component]
fn TabsDemo() -> impl IntoView {
    let active = RwSignal::new(0_usize);
    view! {
        <section class="panel">
            <h2>"Tabs"</h2>
            <p class="hint">
                "For switching between sibling views of one resource. Navigation between "
                "different resources belongs in the sidebar."
            </p>
            <nav class="tabs">
                <button
                    class:active=move || active.get() == 0
                    on:click=move |_| active.set(0)
                >
                    "Books"
                </button>
                <button
                    class:active=move || active.get() == 1
                    on:click=move |_| active.set(1)
                >
                    "Series"
                </button>
                <button
                    class:active=move || active.get() == 2
                    on:click=move |_| active.set(2)
                >
                    "Archived"
                </button>
            </nav>
            <p class="hint">
                "Showing panel "
                {move || active.get() + 1}
                " of 3."
            </p>
        </section>
    }
}

#[component]
fn ReadingZones() -> impl IntoView {
    let expanded = RwSignal::new(true);
    view! {
        <section class="panel">
            <h2>"Reading zones"</h2>
            <p class="hint">
                "Extracted chapter text and segment text are the only places a user reads "
                "prose rather than scanning data, so they get the serif, relaxed leading, and a "
                "capped measure. Everything else stays in the sans control zone."
            </p>

            <h3 class="sg-group">"Chapter disclosure"</h3>
            <ol class="list">
                <li>
                    <button
                        class="chapter-toggle"
                        aria-expanded=move || expanded.get().to_string()
                        on:click=move |_| expanded.update(|e| *e = !*e)
                    >
                        <Icon
                            glyph=Glyph::ChevronRight
                            size=IconSize::Sm
                            class="icon-chevron"
                        />
                        "A Long-expected Party"
                    </button>
                    <Show when=move || expanded.get()>
                        <pre class="chapter-text">
                            "When Mr. Bilbo Baggins of Bag End announced that he would shortly be celebrating his eleventy-first birthday with a party of special magnificence, there was much talk and excitement in Hobbiton.\n\nBilbo was very rich and very peculiar, and had been the wonder of the Shire for sixty years, ever since his remarkable disappearance and unexpected return."
                        </pre>
                    </Show>
                </li>
                <li>
                    <button class="chapter-toggle" aria-expanded="false">
                        <Icon
                            glyph=Glyph::ChevronRight
                            size=IconSize::Sm
                            class="icon-chevron"
                        />
                        "The Shadow of the Past"
                    </button>
                </li>
            </ol>

            <h3 class="sg-group">"Audit player and segment rows"</h3>
            <div class="player-bar">
                <span class="player-label">"Segment 12"</span>
                <audio controls></audio>
            </div>
            <ul class="segment-list">
                <li class="segment-row">
                    <button class="btn btn-icon btn-sm" aria-label="Play segment 11">
                        <Icon glyph=Glyph::Play size=IconSize::Sm />
                    </button>
                    <span class="segment-text">
                        "\"I am not going to do anything of the sort,\" said Frodo, \"and I wish you would not talk about it.\""
                    </span>
                    <span class="review-controls">
                        <Badge tone=Tone::Success label="Ok" glyph=Glyph::Check />
                    </span>
                </li>
                <li class="segment-row is-flagged">
                    <button class="btn btn-icon btn-sm" aria-label="Play segment 12">
                        <Icon glyph=Glyph::Play size=IconSize::Sm />
                    </button>
                    <span class="segment-text">
                        "He had a tremendous dislike of boats and of all water, and was unsettled by the thought of the river."
                    </span>
                    <span class="findings">
                        <Badge tone=Tone::Warning label="Dead air 4.2s–6.8s" glyph=Glyph::Warning />
                        <Badge tone=Tone::Warning label="Noise 11.0s–12.4s" glyph=Glyph::Warning />
                    </span>
                    <span class="review-controls">
                        <button class="btn btn-ghost btn-icon btn-sm" aria-label="Mark ok">
                            <Icon glyph=Glyph::Check size=IconSize::Sm />
                        </button>
                        <button class="btn btn-ghost btn-icon btn-sm" aria-label="Mark flagged">
                            <Icon glyph=Glyph::Flag size=IconSize::Sm />
                        </button>
                    </span>
                </li>
            </ul>
        </section>
    }
}
