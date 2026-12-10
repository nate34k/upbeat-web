use common::UploadRecord;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api;
use crate::components::{local_time, Icon};
use crate::ctx;

#[component]
pub fn History() -> impl IntoView {
    let ctx = ctx();
    let uploads = RwSignal::new(None::<Result<Vec<UploadRecord>, String>>);
    let query = RwSignal::new(String::new());
    let show_dry = RwSignal::new(true);
    let expanded = RwSignal::new(None::<i64>);

    Effect::new(move |_| {
        ctx.uploads_rev.track();
        spawn_local(async move { uploads.set(Some(api::get("/api/uploads").await)) });
    });

    let remove = move |id: i64| {
        spawn_local(async move {
            match api::delete::<serde_json::Value>(&format!("/api/uploads/{id}")).await {
                Ok(_) => {
                    ctx.ok("Removed from history");
                    ctx.uploads_rev.update(|n| *n += 1);
                }
                Err(e) => ctx.err(e),
            }
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h1>"Upload history"</h1>
                    <p class="muted">"Every upload (and dry run) is recorded with the exact form that was sent."</p>
                </div>
            </header>
            <div class="toolbar">
                <div class="search">
                    <Icon name="search" />
                    <input placeholder="Search artist, title, tracker…" prop:value=move || query.get() on:input=move |ev| query.set(event_target_value(&ev)) />
                </div>
                <label class="check"><input type="checkbox" prop:checked=move || show_dry.get() on:change=move |ev| show_dry.set(event_target_checked(&ev)) />"Show dry runs"</label>
            </div>
            <section class="card flush">
                {move || match uploads.get() {
                    None => view! { <div class="empty">"Loading…"</div> }.into_any(),
                    Some(Err(e)) => view! { <div class="empty">{e}</div> }.into_any(),
                    Some(Ok(list)) => {
                        let q = query.get().to_lowercase();
                        let list: Vec<_> = list
                            .into_iter()
                            .filter(|u| show_dry.get() || !u.dry_run)
                            .filter(|u| q.is_empty() || format!("{} {} {} {}", u.artist, u.title, u.tracker, u.version).to_lowercase().contains(&q))
                            .collect();
                        if list.is_empty() {
                            return view! { <div class="empty">"No uploads recorded yet."</div> }.into_any();
                        }
                        view! {
                            <table class="table">
                                <thead>
                                    <tr><th>"When"</th><th>"Tracker"</th><th>"Release"</th><th>"Version"</th><th>"Result"</th><th></th></tr>
                                </thead>
                                <tbody>
                                    {list
                                        .into_iter()
                                        .map(|u| {
                                            let id = u.id;
                                            let form = u.form.clone();
                                            view! {
                                                <tr class="clickable" on:click=move |_| expanded.update(|e| *e = if *e == Some(id) { None } else { Some(id) })>
                                                    <td class="muted small nowrap">{local_time(&u.created_at)}</td>
                                                    <td><span class={if u.tracker == "RED" { "tracker red" } else { "tracker ops" }}>{u.tracker.clone()}</span></td>
                                                    <td><div class="strong">{u.title.clone()}</div><div class="muted small">{u.artist.clone()}</div></td>
                                                    <td>{u.version.clone()}</td>
                                                    <td>
                                                        {if u.dry_run {
                                                            view! { <span class="pill neutral">"dry run"</span> }.into_any()
                                                        } else if u.success {
                                                            view! { <span class="pill ok">"uploaded"</span> }.into_any()
                                                        } else {
                                                            view! { <span class="pill bad" title=u.error.clone().unwrap_or_default()>"failed"</span> }.into_any()
                                                        }}
                                                    </td>
                                                    <td class="nowrap right">
                                                        {u.url.clone().map(|url| view! { <a class="icon-btn" href=url target="_blank" rel="noopener" title="Open on tracker" on:click=|ev| ev.stop_propagation()><Icon name="external" /></a> })}
                                                        {u.job_id.map(|j| view! { <a class="icon-btn" href=format!("/jobs/{j}") title="Job log" on:click=|ev| ev.stop_propagation()><Icon name="activity" /></a> })}
                                                        <button class="icon-btn" title="Remove from history" on:click=move |ev| { ev.stop_propagation(); remove(id) }><Icon name="trash" /></button>
                                                    </td>
                                                </tr>
                                                <Show when=move || expanded.get() == Some(id)>
                                                    <tr class="details-row">
                                                        <td colspan="6">
                                                            {u.error.clone().map(|e| view! { <div class="issue error"><Icon name="alert" />{e}</div> })}
                                                            {u.cover_url.clone().map(|c| view! { <div class="muted small">"Cover: "<a class="link" href=c.clone() target="_blank">{c.clone()}</a></div> })}
                                                            {u.torrent_path.clone().map(|t| view! { <div class="muted small">"Torrent: "{t}</div> })}
                                                            <table class="kv">
                                                                {form.clone().into_iter().map(|(k, v)| view! { <tr><td class="mono muted">{k}</td><td class="pre">{v}</td></tr> }).collect_view()}
                                                            </table>
                                                        </td>
                                                    </tr>
                                                </Show>
                                            }
                                        })
                                        .collect_view()}
                                </tbody>
                            </table>
                        }
                        .into_any()
                    }
                }}
            </section>
        </div>
    }
}
