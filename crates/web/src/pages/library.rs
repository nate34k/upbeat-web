use common::{format_bytes, format_duration, Level, ReleaseSummary};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;
use crate::components::Icon;
use crate::ctx;

#[component]
pub fn Library() -> impl IntoView {
    let ctx = ctx();
    let releases = RwSignal::new(None::<Result<Vec<ReleaseSummary>, String>>);
    let query = RwSignal::new(String::new());
    let filter = RwSignal::new("all");
    let loading = RwSignal::new(false);

    let load = move || {
        loading.set(true);
        spawn_local(async move {
            releases.set(Some(api::get("/api/releases").await));
            loading.set(false);
        });
    };
    Effect::new(move |_| {
        ctx.releases_rev.track();
        load();
    });

    let tab = move |key: &'static str, label: &'static str| {
        view! { <button class=move || if filter.get() == key { "tab active" } else { "tab" } on:click=move |_| filter.set(key)>{label}</button> }
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h1>"Library"</h1>
                    <p class="muted">{move || ctx.settings.get().map(|s| format!("Releases in {}", s.inbox_dir)).unwrap_or_default()}</p>
                </div>
                <button class="btn ghost" on:click=move |_| load() disabled=move || loading.get()>
                    <span class:spin=move || loading.get()><Icon name="refresh" /></span>"Rescan"
                </button>
            </header>
            <div class="toolbar">
                <div class="search">
                    <Icon name="search" />
                    <input placeholder="Filter by artist, album or folder…" prop:value=move || query.get() on:input=move |ev| query.set(event_target_value(&ev)) />
                </div>
                <div class="tabs inline">
                    {tab("all", "All")}
                    {tab("ready", "Ready")}
                    {tab("issues", "Has issues")}
                    {tab("uploaded", "Uploaded")}
                </div>
            </div>
            {move || match releases.get() {
                None => view! { <div class="empty">"Scanning inbox…"</div> }.into_any(),
                Some(Err(e)) => view! { <div class="empty"><Icon name="alert" />" "{e}</div> }.into_any(),
                Some(Ok(list)) => {
                    let q = query.get().to_lowercase();
                    let f = filter.get();
                    let list: Vec<_> = list
                        .into_iter()
                        .filter(|r| q.is_empty() || format!("{} {} {}", r.artist, r.album, r.folder_name).to_lowercase().contains(&q))
                        .filter(|r| {
                            let errors = r.issues.iter().any(|i| i.level == Level::Error);
                            match f {
                                "ready" => !errors && r.uploaded.is_empty(),
                                "issues" => errors,
                                "uploaded" => !r.uploaded.is_empty(),
                                _ => true,
                            }
                        })
                        .collect();
                    if list.is_empty() {
                        return view! {
                            <div class="empty big">
                                <Icon name="disc" size=40 />
                                <p>"No releases found."</p>
                                <p class="muted small">"Drop album folders into the inbox, or download some with tidal-dl-ng."</p>
                            </div>
                        }.into_any();
                    }
                    view! {
                        <div class="release-grid">
                            {list.into_iter().map(|r| view! { <ReleaseCard r=r /> }).collect_view()}
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}

#[component]
fn ReleaseCard(r: ReleaseSummary) -> impl IntoView {
    let errors = r.issues.iter().filter(|i| i.level == Level::Error).count();
    let warnings = r.issues.iter().filter(|i| i.level == Level::Warning).count();
    let href = format!("/release/{}", r.id);
    let cover = format!("/api/releases/{}/cover?v={}", r.id, r.modified);
    let khz = if r.sample_rate > 0 { format!("{:.1} kHz", r.sample_rate as f64 / 1000.0).replace(".0 ", " ") } else { String::new() };
    view! {
        <a class="release-card" href=href>
            <div class="cover-wrap">
                <img class="cover" src=cover loading="lazy" onerror="this.classList.add('missing')" />
                <div class="cover-fallback"><Icon name="music" size=36 /></div>
                <div class="cover-badges">
                    <span class={if r.bit_depth > 16 { "fmt hi" } else { "fmt" }}>{r.format_label.clone()}</span>
                </div>
            </div>
            <div class="release-body">
                <div class="release-title truncate" title=r.album.clone()>{r.album.clone()}</div>
                <div class="release-artist truncate">{r.artist.clone()}{r.year.map(|y| format!(" · {y}"))}</div>
                <div class="release-folder truncate" title=r.path.clone()>{r.folder_name.clone()}</div>
                <div class="release-meta muted small">
                    <span>{format!("{} tracks", r.track_count)}</span>
                    <span>{format_duration(r.duration_secs)}</span>
                    <span>{khz}</span>
                    <span>{format_bytes(r.size_bytes)}</span>
                </div>
                <div class="release-flags">
                    {(errors > 0).then(|| view! { <span class="pill bad">{format!("{errors} error(s)")}</span> })}
                    {(warnings > 0).then(|| view! { <span class="pill warn">{format!("{warnings} warning(s)")}</span> })}
                    {(errors == 0 && warnings == 0).then(|| view! { <span class="pill ok">"clean"</span> })}
                    {r.uploaded.iter().map(|u| view! { <span class="pill accent">{u.clone()}</span> }).collect_view()}
                </div>
            </div>
        </a>
    }
}
