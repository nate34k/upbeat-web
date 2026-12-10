//! Reusable UI pieces.

use common::{Issue, Job, JobStatus, Level};
use leptos::prelude::*;

use crate::ctx;

fn icon_path(name: &str) -> &'static str {
    match name {
        "home" => "M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z",
        "disc" => "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 7a3 3 0 1 1 0 6 3 3 0 0 1 0-6z",
        "activity" => "M22 12h-4l-3 9L9 3l-3 9H2",
        "history" => "M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5M12 7v5l3 3",
        "terminal" => "M4 17l6-6-6-6M12 19h8",
        "settings" => "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z",
        "sidebar" => "M3 4h18v16H3zM9 4v16",
        "refresh" => "M21 12a9 9 0 1 1-2.6-6.4L21 8M21 3v5h-5",
        "play" => "M6 4l14 8-14 8z",
        "x" => "M18 6 6 18M6 6l12 12",
        "check" => "M20 6 9 17l-5-5",
        "alert" => "M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z",
        "info" => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 16v-4M12 8h.01",
        "upload" => "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M17 8l-5-5-5 5M12 3v12",
        "download" => "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3",
        "tag" => "M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L2 12V2h10l8.6 8.6a2 2 0 0 1 0 2.8zM7 7h.01",
        "image" => "M3 3h18v18H3zM8.5 10a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3zM21 15l-5-5L5 21",
        "file" => "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6",
        "folder" => "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z",
        "trash" => "M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6",
        "plus" => "M12 5v14M5 12h14",
        "edit" => "M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z",
        "wave" => "M2 12h2M6 8v8M10 4v16M14 7v10M18 10v4M22 12h-2",
        "external" => "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6M15 3h6v6M10 14 21 3",
        "search" => "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM21 21l-4.3-4.3",
        "chevron" => "M9 18l6-6-6-6",
        "zap" => "M13 2 3 14h9l-1 8 10-12h-9z",
        "clock" => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 6v6l4 2",
        "music" => "M9 18V5l12-2v13M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM18 19a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
        "save" => "M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2zM17 21v-8H7v8M7 3v5h8",
        "copy" => "M20 9h-9a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h9a2 2 0 0 0 2-2v-9a2 2 0 0 0-2-2zM5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1",
        "shield" => "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z",
        "stop" => "M6 6h12v12H6z",
        "zoom" => "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM21 21l-4.3-4.3M11 8v6M8 11h6",
        _ => "M12 12h.01",
    }
}

#[component]
pub fn Icon(name: &'static str, #[prop(optional)] size: Option<u32>) -> impl IntoView {
    let s = size.unwrap_or(18);
    view! {
        <svg class="icon" width=s height=s viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d=icon_path(name) />
        </svg>
    }
}

#[component]
pub fn Toasts() -> impl IntoView {
    let ctx = ctx();
    view! {
        <div class="toasts">
            <For each=move || ctx.toasts.get() key=|t| t.0 let:t>
                <div class={if t.2 { "toast error" } else { "toast" }}>
                    <Icon name={if t.2 { "alert" } else { "check" }} />
                    <span>{t.1.clone()}</span>
                </div>
            </For>
        </div>
    }
}

pub fn status_class(s: JobStatus) -> &'static str {
    match s {
        JobStatus::Queued => "pill neutral",
        JobStatus::Running => "pill running",
        JobStatus::Succeeded => "pill ok",
        JobStatus::Failed => "pill bad",
        JobStatus::Cancelled | JobStatus::Interrupted => "pill warn",
    }
}

#[component]
pub fn StatusPill(status: JobStatus) -> impl IntoView {
    view! { <span class=status_class(status)>{status.as_str()}</span> }
}

#[component]
pub fn Progress(#[prop(into)] value: Signal<f32>, #[prop(optional, into)] active: Signal<bool>) -> impl IntoView {
    view! {
        <div class="progress" class:active=move || active.get()>
            <div class="progress-bar" style=move || format!("width:{:.1}%", value.get() * 100.0)></div>
        </div>
    }
}

#[component]
pub fn IssueList(issues: Vec<Issue>) -> impl IntoView {
    if issues.is_empty() {
        return view! { <div class="issue ok"><Icon name="check" />"No problems found"</div> }.into_any();
    }
    view! {
        <div class="issues">
            {issues
                .into_iter()
                .map(|i| {
                    let (cls, icon) = match i.level {
                        Level::Error => ("issue error", "alert"),
                        Level::Warning => ("issue warn", "alert"),
                        Level::Info => ("issue info", "info"),
                    };
                    view! { <div class=cls><Icon name=icon />{i.message}</div> }
                })
                .collect_view()}
        </div>
    }
    .into_any()
}

#[component]
pub fn Toggle(#[prop(into)] label: String, checked: RwSignal<bool>, #[prop(optional, into)] hint: String) -> impl IntoView {
    view! {
        <label class="toggle">
            <input type="checkbox" prop:checked=move || checked.get() on:change=move |ev| checked.set(event_target_checked(&ev)) />
            <span class="switch"></span>
            <span class="toggle-text">
                <span>{label}</span>
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint.clone()}</span> })}
            </span>
        </label>
    }
}

pub fn time_ago(iso: &str) -> String {
    let then = js_sys::Date::parse(iso);
    if then.is_nan() {
        return iso.to_string();
    }
    let secs = ((js_sys::Date::now() - then) / 1000.0).max(0.0) as i64;
    match secs {
        0..=9 => "just now".into(),
        10..=59 => format!("{secs}s ago"),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        _ => {
            let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(iso));
            d.to_locale_date_string("default", &wasm_bindgen::JsValue::UNDEFINED).as_string().unwrap_or_default()
        }
    }
}

pub fn local_time(iso: &str) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(iso));
    d.to_locale_string("default", &wasm_bindgen::JsValue::UNDEFINED).as_string().unwrap_or_default()
}

pub fn job_duration(job: &Job) -> String {
    let Some(start) = job.started_at.as_deref() else { return String::new() };
    let s = js_sys::Date::parse(start);
    let e = job.finished_at.as_deref().map(js_sys::Date::parse).unwrap_or_else(js_sys::Date::now);
    if s.is_nan() || e.is_nan() {
        return String::new();
    }
    let secs = ((e - s) / 1000.0).max(0.0);
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        common::format_duration(secs)
    }
}

/// A compact row describing a job, linking to its detail page.
#[component]
pub fn JobRow(job: Job) -> impl IntoView {
    let href = format!("/jobs/{}", job.id);
    let active = job.status.is_active();
    let progress = job.progress;
    view! {
        <a class="job-row" href=href>
            <div class="job-main">
                <div class="job-title">
                    <span class="job-kind">{job.kind.label()}</span>
                    <span class="truncate">{job.title.clone()}</span>
                </div>
                <div class="job-sub muted small">
                    <span>{job.step.clone()}</span>
                    <span>"·"</span>
                    <span>{time_ago(&job.created_at)}</span>
                    {(!job_duration(&job).is_empty()).then(|| view! { <span>"·"</span><span>{job_duration(&job)}</span> })}
                </div>
                {active.then(|| view! { <Progress value=Signal::derive(move || progress) active=Signal::derive(|| true) /> })}
            </div>
            <StatusPill status=job.status />
        </a>
    }
}

/// Render a log line with a level class.
pub fn log_class(level: &str) -> &'static str {
    match level {
        "error" => "log error",
        "warn" => "log warn",
        "debug" | "output" => "log debug",
        _ => "log",
    }
}
