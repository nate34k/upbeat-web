use common::{ReleaseSummary, Stats, SystemStatus, UploadRecord};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;
use crate::components::{time_ago, Icon, JobRow};
use crate::ctx;

#[component]
fn StatCard(label: &'static str, icon: &'static str, value: Signal<String>, accent: &'static str) -> impl IntoView {
    view! {
        <div class=format!("stat-card {accent}")>
            <div class="stat-icon"><Icon name=icon size=20 /></div>
            <div>
                <div class="stat-value">{move || value.get()}</div>
                <div class="stat-label">{label}</div>
            </div>
        </div>
    }
}

#[component]
pub fn Dashboard() -> impl IntoView {
    let ctx = ctx();
    let stats = RwSignal::new(None::<Stats>);
    let status = RwSignal::new(None::<SystemStatus>);
    let releases = RwSignal::new(Vec::<ReleaseSummary>::new());
    let uploads = RwSignal::new(Vec::<UploadRecord>::new());

    let active = Memo::new(move |_| ctx.jobs.with(|j| j.iter().filter(|j| j.status.is_active()).count()));
    Effect::new(move |_| {
        ctx.releases_rev.track();
        ctx.uploads_rev.track();
        active.track();
        spawn_local(async move {
            if let Ok(s) = api::get::<Stats>("/api/stats").await {
                stats.set(Some(s));
            }
            if let Ok(r) = api::get::<Vec<ReleaseSummary>>("/api/releases").await {
                releases.set(r);
            }
            if let Ok(u) = api::get::<Vec<UploadRecord>>("/api/uploads?limit=6").await {
                uploads.set(u);
            }
        });
    });
    spawn_local(async move {
        if let Ok(s) = api::get::<SystemStatus>("/api/status").await {
            status.set(Some(s));
        }
    });

    let stat = move |f: fn(&Stats) -> String| Signal::derive(move || stats.get().map(|s| f(&s)).unwrap_or_else(|| "–".into()));

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h1>"Dashboard"</h1>
                    <p class="muted">"Your releases, jobs and uploads at a glance."</p>
                </div>
                <a class="btn primary" href="/library"><Icon name="disc" />"Open library"</a>
            </header>

            <div class="stats-grid">
                <StatCard label="Releases in inbox" icon="disc" value=stat(|s| s.releases.to_string()) accent="violet" />
                <StatCard label="Active jobs" icon="activity" value=stat(|s| s.active_jobs.to_string()) accent="cyan" />
                <StatCard label="Live uploads" icon="upload" value=stat(|s| s.uploads_live.to_string()) accent="green" />
                <StatCard label="Failed jobs" icon="alert" value=stat(|s| s.failed_jobs.to_string()) accent="rose" />
            </div>

            <div class="grid-2">
                <section class="card">
                    <div class="card-head">
                        <h2>"Recent jobs"</h2>
                        <a class="link" href="/jobs">"All jobs"<Icon name="chevron" size=14 /></a>
                    </div>
                    <div class="job-list">
                        {move || {
                            let jobs: Vec<_> = ctx.jobs.get().into_iter().take(6).collect();
                            if jobs.is_empty() {
                                view! { <div class="empty small">"No jobs yet — open a release to start one."</div> }.into_any()
                            } else {
                                jobs.into_iter().map(|j| view! { <JobRow job=j /> }).collect_view().into_any()
                            }
                        }}
                    </div>
                </section>

                <section class="card">
                    <div class="card-head">
                        <h2>"Needs attention"</h2>
                        <a class="link" href="/library">"Library"<Icon name="chevron" size=14 /></a>
                    </div>
                    <div class="mini-list">
                        {move || {
                            let list: Vec<_> = releases
                                .get()
                                .into_iter()
                                .filter(|r| r.uploaded.is_empty())
                                .take(6)
                                .collect();
                            if list.is_empty() {
                                return view! { <div class="empty small">"Inbox is empty or everything is uploaded."</div> }.into_any();
                            }
                            list.into_iter()
                                .map(|r| {
                                    let errors = r.issues.iter().filter(|i| i.level == common::Level::Error).count();
                                    let href = format!("/release/{}", r.id);
                                    let cover = format!("/api/releases/{}/cover", r.id);
                                    view! {
                                        <a class="mini-row" href=href>
                                            <img class="thumb" src=cover loading="lazy" onerror="this.style.visibility='hidden'" />
                                            <div class="grow truncate">
                                                <div class="truncate strong">{r.album.clone()}</div>
                                                <div class="muted small truncate">{r.artist.clone()}</div>
                                            </div>
                                            {if errors > 0 {
                                                view! { <span class="pill bad">{format!("{errors} issue(s)")}</span> }.into_any()
                                            } else {
                                                view! { <span class="pill ok">"ready"</span> }.into_any()
                                            }}
                                        </a>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                </section>

                <section class="card">
                    <div class="card-head">
                        <h2>"Latest uploads"</h2>
                        <a class="link" href="/history">"History"<Icon name="chevron" size=14 /></a>
                    </div>
                    <div class="mini-list">
                        {move || {
                            let list = uploads.get();
                            if list.is_empty() {
                                return view! { <div class="empty small">"Nothing uploaded yet."</div> }.into_any();
                            }
                            list.into_iter()
                                .map(|u| {
                                    view! {
                                        <div class="mini-row">
                                            <span class={if u.tracker == "RED" { "tracker red" } else { "tracker ops" }}>{u.tracker.clone()}</span>
                                            <div class="grow truncate">
                                                <div class="truncate strong">{format!("{} – {}", u.artist, u.title)}</div>
                                                <div class="muted small">{format!("{} · {}", u.version, time_ago(&u.created_at))}</div>
                                            </div>
                                            {if u.dry_run {
                                                view! { <span class="pill neutral">"dry run"</span> }.into_any()
                                            } else if u.success {
                                                view! { <span class="pill ok">"live"</span> }.into_any()
                                            } else {
                                                view! { <span class="pill bad">"failed"</span> }.into_any()
                                            }}
                                        </div>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                </section>

                <section class="card">
                    <div class="card-head"><h2>"System"</h2></div>
                    {move || match status.get() {
                        None => view! { <div class="empty small">"Checking tools…"</div> }.into_any(),
                        Some(s) => view! {
                            <div class="tool-list">
                                {s.tools.into_iter().map(|t| view! {
                                    <div class="tool">
                                        <span class={if t.available { "dot ok" } else { "dot bad" }}></span>
                                        <span class="strong">{t.name.clone()}</span>
                                        <span class="muted small truncate">{if t.available { t.version.clone() } else { "not installed".into() }}</span>
                                    </div>
                                }).collect_view()}
                                <div class="tool">
                                    <span class={if s.inbox_ok { "dot ok" } else { "dot bad" }}></span>
                                    <span class="strong">"Inbox folder"</span>
                                    <span class="muted small">{if s.inbox_ok { "writable" } else { "missing / read-only" }}</span>
                                </div>
                                <div class="tool">
                                    <span class={if s.output_ok { "dot ok" } else { "dot bad" }}></span>
                                    <span class="strong">"Output folder"</span>
                                    <span class="muted small">{if s.output_ok { "writable" } else { "missing / read-only" }}</span>
                                </div>
                                <div class="tool">
                                    <span class="dot ok"></span>
                                    <span class="strong">"Network"</span>
                                    <span class="muted small">"Offline until you upload"</span>
                                </div>
                            </div>
                        }.into_any(),
                    }}
                </section>
            </div>
        </div>
    }
}
