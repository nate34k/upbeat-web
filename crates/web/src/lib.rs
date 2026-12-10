//! upbeat-web front-end (Leptos, client-side rendered, compiled to WASM).

mod api;
mod components;
mod pages;

use common::{Event, Job, JobLog, Settings};
use components::{Icon, Toasts};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::{Route, Router, Routes, A};
use leptos_router::hooks::use_location;
use leptos_router::path;
use wasm_bindgen::prelude::*;

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub jobs: RwSignal<Vec<Job>>,
    pub releases_rev: RwSignal<u64>,
    pub uploads_rev: RwSignal<u64>,
    pub logs: RwSignal<Vec<(u64, JobLog)>>,
    pub log_seq: RwSignal<u64>,
    pub toasts: RwSignal<Vec<(u64, String, bool)>>,
    pub connected: RwSignal<bool>,
    pub settings: RwSignal<Option<Settings>>,
}

impl AppCtx {
    pub fn toast(&self, msg: impl Into<String>, error: bool) {
        let id = js_sys::Date::now() as u64 + (js_sys::Math::random() * 1000.0) as u64;
        let toasts = self.toasts;
        toasts.update(|t| t.push((id, msg.into(), error)));
        gloo_timers::callback::Timeout::new(if error { 8000 } else { 4000 }, move || {
            toasts.update(|t| t.retain(|x| x.0 != id));
        })
        .forget();
    }

    pub fn ok(&self, msg: impl Into<String>) {
        self.toast(msg, false)
    }

    pub fn err(&self, msg: impl Into<String>) {
        self.toast(msg, true)
    }

    pub fn upsert_job(&self, job: Job) {
        self.jobs.update(|jobs| {
            if let Some(j) = jobs.iter_mut().find(|j| j.id == job.id) {
                *j = job;
            } else {
                jobs.insert(0, job);
                jobs.sort_by(|a, b| b.id.cmp(&a.id));
                jobs.truncate(300);
            }
        });
    }

    pub fn reload_jobs(&self) {
        let jobs = self.jobs;
        spawn_local(async move {
            if let Ok(list) = api::get::<Vec<Job>>("/api/jobs?limit=300").await {
                jobs.set(list);
            }
        });
    }
}

pub fn ctx() -> AppCtx {
    expect_context::<AppCtx>()
}

pub fn apply_theme(theme: &str) {
    if let Some(el) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.document_element()) {
        let _ = el.set_attribute("data-theme", theme);
    }
}

fn connect_events(ctx: AppCtx) {
    let Ok(es) = web_sys::EventSource::new("/api/events") else { return };
    let on_msg = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
        let Some(text) = ev.data().as_string() else { return };
        let Ok(event) = serde_json::from_str::<Event>(&text) else { return };
        match event {
            Event::Job { job } => {
                let finished = !job.status.is_active();
                ctx.upsert_job(job);
                if finished {
                    ctx.releases_rev.update(|n| *n += 1);
                }
            }
            Event::Log { log } => {
                let seq = ctx.log_seq.get_untracked() + 1;
                ctx.log_seq.set(seq);
                ctx.logs.update(|l| {
                    l.push((seq, log));
                    if l.len() > 6000 {
                        l.drain(..1000);
                    }
                });
            }
            Event::ReleasesChanged => ctx.releases_rev.update(|n| *n += 1),
            Event::UploadRecorded => ctx.uploads_rev.update(|n| *n += 1),
        }
    });
    es.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
    on_msg.forget();
    let on_open = Closure::<dyn FnMut()>::new(move || {
        ctx.connected.set(true);
        ctx.reload_jobs();
    });
    es.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    on_open.forget();
    let on_err = Closure::<dyn FnMut()>::new(move || ctx.connected.set(false));
    es.set_onerror(Some(on_err.as_ref().unchecked_ref()));
    on_err.forget();
    std::mem::forget(es);
}

#[component]
fn NavItem(href: &'static str, icon: &'static str, label: &'static str, #[prop(optional)] badge: Option<Signal<usize>>) -> impl IntoView {
    let loc = use_location();
    let active = move || {
        let p = loc.pathname.get();
        if href == "/" { p == "/" } else { p.starts_with(href) || (href == "/library" && p.starts_with("/release")) }
    };
    view! {
        <A href=href attr:class=move || if active() { "nav-item active" } else { "nav-item" }>
            <Icon name=icon />
            <span class="nav-label">{label}</span>
            {move || badge.map(|b| b.get()).filter(|n| *n > 0).map(|n| view! { <span class="nav-badge">{n}</span> })}
        </A>
    }
}

#[component]
fn Shell() -> impl IntoView {
    let ctx = ctx();
    let active = Signal::derive(move || ctx.jobs.with(|j| j.iter().filter(|j| j.status.is_active()).count()));
    let collapsed = RwSignal::new(false);
    view! {
        <div class="app" class:collapsed=move || collapsed.get()>
            <aside class="sidebar">
                <div class="brand">
                    <div class="logo">
                        <svg viewBox="0 0 32 32" width="28" height="28">
                            <defs>
                                <linearGradient id="lg" x1="0" y1="0" x2="1" y2="1">
                                    <stop offset="0" stop-color="#8b5cf6" />
                                    <stop offset="1" stop-color="#22d3ee" />
                                </linearGradient>
                            </defs>
                            <rect width="32" height="32" rx="9" fill="url(#lg)" />
                            <path d="M7 18v-4M11 22V10M15 19v-6M19 24V8M23 20v-8M27 17v-2" stroke="white" stroke-width="2.2" stroke-linecap="round" />
                        </svg>
                    </div>
                    <div class="brand-text">
                        <span class="brand-name">"upbeat"</span>
                        <span class="brand-sub">"web"</span>
                    </div>
                    <button class="icon-btn collapse-btn" title="Collapse sidebar" on:click=move |_| collapsed.update(|c| *c = !*c)>
                        <Icon name="sidebar" />
                    </button>
                </div>
                <nav class="nav">
                    <NavItem href="/" icon="home" label="Dashboard" />
                    <NavItem href="/library" icon="disc" label="Library" />
                    <NavItem href="/jobs" icon="activity" label="Jobs" badge=active />
                    <NavItem href="/history" icon="history" label="Uploads" />
                    <NavItem href="/tidal" icon="terminal" label="tidal-dl-ng" />
                    <NavItem href="/settings" icon="settings" label="Settings" />
                </nav>
                <div class="sidebar-foot">
                    <span class=move || if ctx.connected.get() { "dot ok" } else { "dot bad" }></span>
                    <span class="muted small nav-label">{move || if ctx.connected.get() { "Live" } else { "Reconnecting…" }}</span>
                    <span class="muted small nav-label push-right">{concat!("v", env!("CARGO_PKG_VERSION"))}</span>
                </div>
            </aside>
            <main class="main">
                <Routes fallback=|| view! { <div class="page"><div class="empty">"Page not found"</div></div> }>
                    <Route path=path!("/") view=pages::dashboard::Dashboard />
                    <Route path=path!("/library") view=pages::library::Library />
                    <Route path=path!("/release/:id") view=pages::release::Release />
                    <Route path=path!("/jobs") view=pages::jobs::Jobs />
                    <Route path=path!("/jobs/:id") view=pages::jobs::JobDetailPage />
                    <Route path=path!("/history") view=pages::history::History />
                    <Route path=path!("/tidal") view=pages::tidal::Tidal />
                    <Route path=path!("/settings") view=pages::settings::SettingsPage />
                </Routes>
            </main>
            <Toasts />
        </div>
    }
}

#[component]
pub fn App() -> impl IntoView {
    let ctx = AppCtx {
        jobs: RwSignal::new(vec![]),
        releases_rev: RwSignal::new(0),
        uploads_rev: RwSignal::new(0),
        logs: RwSignal::new(vec![]),
        log_seq: RwSignal::new(0),
        toasts: RwSignal::new(vec![]),
        connected: RwSignal::new(false),
        settings: RwSignal::new(None),
    };
    provide_context(ctx);
    connect_events(ctx);
    ctx.reload_jobs();
    spawn_local(async move {
        if let Ok(s) = api::get::<Settings>("/api/settings").await {
            apply_theme(&s.theme);
            ctx.settings.set(Some(s));
        }
    });
    view! {
        <Router>
            <Shell />
        </Router>
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
