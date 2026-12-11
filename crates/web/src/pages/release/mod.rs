mod files;
mod overview;
mod spectro;
mod tags;
mod upload;

use common::{format_bytes, format_duration, ReleaseDetail};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_params_map, use_query_map};

use crate::api;
use crate::components::{Icon, Progress};
use crate::ctx;

#[derive(Clone, Copy)]
pub struct ReleaseCtx {
    pub id: Memo<String>,
    pub detail: RwSignal<Option<Result<ReleaseDetail, String>>>,
    /// Bumped to force image reloads (cover / spectrograms).
    pub img_rev: RwSignal<u64>,
}

impl ReleaseCtx {
    pub fn reload(&self) {
        let (id, detail) = (self.id.get_untracked(), self.detail);
        spawn_local(async move {
            let r = api::get::<ReleaseDetail>(&format!("/api/releases/{id}")).await;
            detail.set(Some(r));
        });
    }
    pub fn with_detail<T>(&self, f: impl FnOnce(&ReleaseDetail) -> T) -> Option<T> {
        self.detail.with(|d| d.as_ref().and_then(|r| r.as_ref().ok()).map(f))
    }
}

pub fn rctx() -> ReleaseCtx {
    expect_context::<ReleaseCtx>()
}

/// Spectrogram review state is remembered per folder in localStorage.
pub fn reviewed_key(folder: &str) -> String {
    format!("upbeat:reviewed:{folder}")
}

pub fn storage() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

#[component]
pub fn Release() -> impl IntoView {
    let app = ctx();
    let params = use_params_map();
    let query = use_query_map();
    let id = Memo::new(move |_| params.with(|p| p.get("id").unwrap_or_default()));
    let tab = Memo::new(move |_| query.with(|q| q.get("tab").unwrap_or_else(|| "overview".into())));
    let rc = ReleaseCtx { id, detail: RwSignal::new(None), img_rev: RwSignal::new(0) };
    provide_context(rc);

    Effect::new(move |_| {
        id.track();
        app.releases_rev.track();
        rc.reload();
    });

    let active_jobs = move || {
        let rid = id.get();
        app.jobs.with(|j| j.iter().filter(|j| j.status.is_active() && j.release_id.as_deref() == Some(rid.as_str())).cloned().collect::<Vec<_>>())
    };

    let tab_link = move |key: &'static str, label: &'static str, icon: &'static str| {
        view! {
            <a class=move || if tab.get() == key { "tab active" } else { "tab" } href=move || format!("/release/{}?tab={key}", id.get())>
                <Icon name=icon size=15 />{label}
            </a>
        }
    };

    view! {
        <div class="page">
            {move || match rc.detail.get() {
                None => view! { <div class="empty">"Loading release…"</div> }.into_any(),
                Some(Err(e)) => view! {
                    <div class="empty big">
                        <Icon name="alert" size=36 />
                        <p>{e}</p>
                        <p class="muted small">"The release may have been renamed or moved by a job."</p>
                        <a class="btn" href="/library">"Back to library"</a>
                    </div>
                }.into_any(),
                Some(Ok(d)) => {
                    let s = d.summary.clone();
                    let cover = format!("/api/releases/{}/cover?v={}-{}", s.id, s.modified, rc.img_rev.get_untracked());
                    view! {
                        <header class="release-head">
                            <img class="release-cover" src=cover onerror="this.classList.add('missing')" />
                            <div class="grow">
                                <a class="link small" href="/library">"← Library"</a>
                                <h1 class="truncate">{s.album.clone()}</h1>
                                <div class="release-artist big">{s.artist.clone()}{s.year.map(|y| format!(" · {y}"))}</div>
                                <div class="chips">
                                    <span class={if s.bit_depth > 16 { "fmt hi" } else { "fmt" }}>{s.format_label.clone()}</span>
                                    {(s.sample_rate > 0).then(|| view! { <span class="chip">{format!("{:.1} kHz", s.sample_rate as f64 / 1000.0)}</span> })}
                                    <span class="chip">{format!("{} tracks", s.track_count)}</span>
                                    <span class="chip">{format_duration(s.duration_secs)}</span>
                                    <span class="chip">{format_bytes(s.size_bytes)}</span>
                                    {s.uploaded.iter().map(|u| view! { <span class="pill accent">{u.clone()}</span> }).collect_view()}
                                </div>
                                <div class="muted small mono truncate" title=s.path.clone()>{s.folder_name.clone()}</div>
                            </div>
                        </header>
                    }.into_any()
                }
            }}

            {move || {
                let jobs = active_jobs();
                (!jobs.is_empty()).then(|| view! {
                    <div class="job-banner">
                        {jobs.into_iter().map(|j| {
                            let p = j.progress;
                            view! {
                                <a class="job-banner-row" href=format!("/jobs/{}", j.id)>
                                    <span class="spin"><Icon name="refresh" size=14 /></span>
                                    <span class="strong">{j.kind.label()}</span>
                                    <span class="muted grow truncate">{j.step.clone()}</span>
                                    <span class="muted">{format!("{:.0}%", p * 100.0)}</span>
                                </a>
                                <Progress value=Signal::derive(move || p) active=Signal::derive(|| true) />
                            }
                        }).collect_view()}
                    </div>
                })
            }}

            <Show when=move || matches!(rc.detail.get(), Some(Ok(_)))>
                <nav class="tabs">
                    {tab_link("overview", "Overview", "disc")}
                    {tab_link("tags", "Tags", "tag")}
                    {tab_link("spectrograms", "Spectrograms", "wave")}
                    {tab_link("files", "Files", "folder")}
                    {tab_link("upload", "Upload", "upload")}
                </nav>
                {move || match tab.get().as_str() {
                    "tags" => view! { <tags::TagsTab /> }.into_any(),
                    "spectrograms" => view! { <spectro::SpectroTab /> }.into_any(),
                    "files" => view! { <files::FilesTab /> }.into_any(),
                    "upload" => view! { <upload::UploadTab /> }.into_any(),
                    _ => view! { <overview::OverviewTab /> }.into_any(),
                }}
            </Show>
        </div>
    }
}
