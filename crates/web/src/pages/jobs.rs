use common::{JobDetail, JobLog, JobStatus};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;

use crate::api;
use crate::components::{job_duration, local_time, log_class, Icon, JobRow, Progress, StatusPill};
use crate::ctx;

#[component]
pub fn Jobs() -> impl IntoView {
    let ctx = ctx();
    let filter = RwSignal::new("all");
    let clear = move |_| {
        spawn_local(async move {
            match api::delete::<serde_json::Value>("/api/jobs").await {
                Ok(v) => {
                    ctx.ok(format!("Cleared {} finished job(s)", v["deleted"]));
                    ctx.reload_jobs();
                }
                Err(e) => ctx.err(e),
            }
        });
    };
    let tab = move |key: &'static str, label: &'static str| {
        view! {
            <button class=move || if filter.get() == key { "tab active" } else { "tab" } on:click=move |_| filter.set(key)>
                {label}
            </button>
        }
    };
    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h1>"Jobs"</h1>
                    <p class="muted">"Everything upbeat-web is doing or has done. Jobs run concurrently; limits are in Settings."</p>
                </div>
                <button class="btn ghost" on:click=clear><Icon name="trash" />"Clear finished"</button>
            </header>
            <div class="tabs">
                {tab("all", "All")}
                {tab("active", "Active")}
                {tab("failed", "Failed")}
                {tab("upload", "Uploads")}
                {tab("tidal", "tidal-dl-ng")}
            </div>
            <section class="card flush">
                <div class="job-list">
                    {move || {
                        let f = filter.get();
                        let jobs: Vec<_> = ctx
                            .jobs
                            .get()
                            .into_iter()
                            .filter(|j| match f {
                                "active" => j.status.is_active(),
                                "failed" => matches!(j.status, JobStatus::Failed | JobStatus::Interrupted),
                                "upload" => j.kind == common::JobKind::Upload,
                                "tidal" => matches!(j.kind, common::JobKind::Tidal | common::JobKind::TidalInstall),
                                _ => true,
                            })
                            .collect();
                        if jobs.is_empty() {
                            view! { <div class="empty">"No jobs here."</div> }.into_any()
                        } else {
                            jobs.into_iter().map(|j| view! { <JobRow job=j /> }).collect_view().into_any()
                        }
                    }}
                </div>
            </section>
        </div>
    }
}

#[component]
pub fn JobDetailPage() -> impl IntoView {
    let ctx = ctx();
    let params = use_params_map();
    let id = move || params.with(|p| p.get("id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0));
    let detail = RwSignal::new(None::<Result<JobDetail, String>>);
    let start_seq = RwSignal::new(0u64);
    let follow = RwSignal::new(true);
    let show_debug = RwSignal::new(true);

    Effect::new(move |_| {
        let id = id();
        start_seq.set(ctx.log_seq.get_untracked());
        spawn_local(async move {
            detail.set(Some(api::get::<JobDetail>(&format!("/api/jobs/{id}")).await));
        });
    });

    let job = move || {
        let jid = id();
        ctx.jobs.with(|jobs| jobs.iter().find(|j| j.id == jid).cloned()).or_else(|| detail.get().and_then(|d| d.ok()).map(|d| d.job))
    };
    let logs = move || -> Vec<JobLog> {
        let jid = id();
        let mut base = detail.get().and_then(|d| d.ok()).map(|d| d.logs).unwrap_or_default();
        let since = start_seq.get();
        let live: Vec<JobLog> = ctx.logs.with(|l| l.iter().filter(|(s, log)| *s > since && log.job_id == jid).map(|(_, l)| l.clone()).collect());
        for l in live {
            if !base.iter().rev().take(50).any(|b| b.ts == l.ts && b.message == l.message) {
                base.push(l);
            }
        }
        if !show_debug.get() {
            base.retain(|l| l.level != "debug");
        }
        base
    };

    let log_ref = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        let n = logs().len();
        if follow.get() && n > 0 {
            if let Some(el) = log_ref.get() {
                el.set_scroll_top(el.scroll_height());
            }
        }
    });

    let cancel = move |_| {
        let jid = id();
        spawn_local(async move {
            match api::post::<_, serde_json::Value>(&format!("/api/jobs/{jid}/cancel"), &()).await {
                Ok(_) => ctx.ok("Cancellation requested"),
                Err(e) => ctx.err(e),
            }
        });
    };

    view! {
        <div class="page">
            {move || match job() {
                None => match detail.get() {
                    Some(Err(e)) => view! { <div class="empty">{e}</div> }.into_any(),
                    _ => view! { <div class="empty">"Loading…"</div> }.into_any(),
                },
                Some(j) => {
                    let active = j.status.is_active();
                    let progress = j.progress;
                    view! {
                        <header class="page-head">
                            <div class="grow">
                                <a class="link small" href="/jobs">"← Jobs"</a>
                                <h1 class="truncate">{j.title.clone()}</h1>
                                <div class="row gap muted small">
                                    <span class="job-kind">{j.kind.label()}</span>
                                    <StatusPill status=j.status />
                                    <span>{format!("#{}", j.id)}</span>
                                    <span>{local_time(&j.created_at)}</span>
                                    {(!job_duration(&j).is_empty()).then(|| view! { <span>{format!("took {}", job_duration(&j))}</span> })}
                                </div>
                            </div>
                            <div class="row gap">
                                {j.release_id.clone().map(|r| view! { <a class="btn ghost" href=format!("/release/{r}")><Icon name="disc" />"Release"</a> })}
                                {active.then(|| view! { <button class="btn danger" on:click=cancel><Icon name="stop" />"Cancel"</button> })}
                            </div>
                        </header>
                        <section class="card">
                            <div class="row between">
                                <span class="strong">{j.step.clone()}</span>
                                <span class="muted">{format!("{:.0}%", progress * 100.0)}</span>
                            </div>
                            <Progress value=Signal::derive(move || progress) active=Signal::derive(move || active) />
                            {j.error.clone().map(|e| view! { <div class="issue error mt"><Icon name="alert" />{e}</div> })}
                        </section>
                    }
                    .into_any()
                }
            }}
            <section class="card flush">
                <div class="card-head padded">
                    <h2>"Log"</h2>
                    <div class="row gap">
                        <label class="check"><input type="checkbox" prop:checked=move || show_debug.get() on:change=move |ev| show_debug.set(event_target_checked(&ev)) />"Tool output"</label>
                        <label class="check"><input type="checkbox" prop:checked=move || follow.get() on:change=move |ev| follow.set(event_target_checked(&ev)) />"Follow"</label>
                    </div>
                </div>
                <div class="logview" node_ref=log_ref>
                    {move || {
                        logs()
                            .into_iter()
                            .map(|l| {
                                let ts = l.ts.get(11..19).unwrap_or("").to_string();
                                view! {
                                    <div class=log_class(&l.level)>
                                        <span class="log-ts">{ts}</span>
                                        <span class="log-msg">{l.message}</span>
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </section>
        </div>
    }
}
