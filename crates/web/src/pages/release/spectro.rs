use common::Job;
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::{rctx, reviewed_key, storage};
use crate::api;
use crate::components::Icon;
use crate::ctx;

#[component]
pub fn SpectroTab() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let mode = RwSignal::new("both");
    let lightbox = RwSignal::new(None::<(usize, &'static str)>);
    let folder = Memo::new(move |_| rc.with_detail(|d| d.summary.folder_name.clone()).unwrap_or_default());
    let reviewed = RwSignal::new(false);
    Effect::new(move |_| {
        let key = reviewed_key(&folder.get());
        reviewed.set(storage().and_then(|s| s.get_item(&key).ok().flatten()).is_some());
    });
    let set_reviewed = move |v: bool| {
        reviewed.set(v);
        if let Some(s) = storage() {
            let key = reviewed_key(&folder.get_untracked());
            let _ = if v { s.set_item(&key, "1") } else { s.remove_item(&key) };
        }
    };
    let files = Memo::new(move |_| rc.with_detail(|d| d.tracks.iter().map(|t| t.file_name.clone()).collect::<Vec<_>>()).unwrap_or_default());
    let url = move |file: &str, kind: &str| {
        format!("/api/releases/{}/spectrogram/{kind}?file={}&v={}", rc.id.get(), api::enc(file), rc.img_rev.get())
    };

    let regen = move |_| {
        let id = rc.id.get_untracked();
        spawn_local(async move {
            match api::post::<_, Job>(&format!("/api/releases/{id}/spectrograms"), &serde_json::json!({"force": true})).await {
                Ok(j) => {
                    app.upsert_job(j);
                    app.ok("Regenerating spectrograms…");
                }
                Err(e) => app.err(e),
            }
        });
    };
    // refresh images when a spectrogram job for this release finishes
    Effect::new(move |prev: Option<usize>| {
        let rid = rc.id.get();
        let done = app.jobs.with(|j| j.iter().filter(|j| j.kind == common::JobKind::Spectrograms && j.release_id.as_deref() == Some(&rid) && !j.status.is_active()).count());
        if prev.is_some_and(|p| p != done) {
            rc.img_rev.update(|n| *n += 1);
        }
        done
    });

    let key_handler = window_event_listener(leptos::ev::keydown, move |ev| {
        if let Some((i, k)) = lightbox.get_untracked() {
            let n = files.get_untracked().len();
            match ev.key().as_str() {
                "Escape" => lightbox.set(None),
                "ArrowRight" | "j" => lightbox.set(Some(((i + 1) % n.max(1), k))),
                "ArrowLeft" | "k" => lightbox.set(Some(((i + n.max(1) - 1) % n.max(1), k))),
                "z" => lightbox.set(Some((i, if k == "full" { "zoom" } else { "full" }))),
                _ => {}
            }
        }
    });
    on_cleanup(move || key_handler.remove());

    let tab = move |key: &'static str, label: &'static str| {
        view! { <button class=move || if mode.get() == key { "tab active" } else { "tab" } on:click=move |_| mode.set(key)>{label}</button> }
    };

    view! {
        <section class="card">
            <div class="card-head">
                <div class="tabs inline">
                    {tab("both", "Full + zoom")}
                    {tab("full", "Full")}
                    {tab("zoom", "Zoomed")}
                </div>
                <div class="row gap">
                    <label class="check reviewed" class:on=move || reviewed.get()>
                        <input type="checkbox" prop:checked=move || reviewed.get() on:change=move |ev| set_reviewed(event_target_checked(&ev)) />
                        "I've reviewed the spectrograms"
                    </label>
                    <button class="btn ghost" on:click=regen><Icon name="refresh" />"Regenerate"</button>
                </div>
            </div>
            <p class="muted small">"Generated locally with SoX and cached. Click an image to enlarge — use ←/→ to step through tracks and Z to toggle zoom."</p>
        </section>
        <div class=move || if mode.get() == "both" { "spectro-grid two" } else { "spectro-grid" }>
            {move || {
                let m = mode.get();
                files.get().into_iter().enumerate().map(|(i, f)| {
                    let kinds: Vec<&'static str> = match m { "full" => vec!["full"], "zoom" => vec!["zoom"], _ => vec!["full", "zoom"] };
                    kinds.into_iter().map(|k| {
                        let src = url(&f, k);
                        let name = f.clone();
                        view! {
                            <figure class="spectro" on:click=move |_| lightbox.set(Some((i, k)))>
                                <img src=src loading="lazy" alt=name.clone() />
                                <figcaption><span class="truncate">{name}</span><span class="pill neutral">{k}</span></figcaption>
                            </figure>
                        }
                    }).collect_view()
                }).collect_view()
            }}
        </div>
        {move || lightbox.get().map(|(i, k)| {
            let list = files.get();
            let f = list.get(i).cloned().unwrap_or_default();
            let n = list.len();
            view! {
                <div class="lightbox" on:click=move |_| lightbox.set(None)>
                    <div class="lightbox-bar" on:click=|ev| ev.stop_propagation()>
                        <span class="strong truncate">{format!("{} / {} · {f}", i + 1, n)}</span>
                        <div class="row gap">
                            <button class="btn ghost" on:click=move |_| lightbox.set(Some(((i + n - 1) % n, k)))>"‹ Prev"</button>
                            <button class="btn ghost" on:click=move |_| lightbox.set(Some((i, if k == "full" { "zoom" } else { "full" })))><Icon name="zoom" />{if k == "full" { "Zoomed" } else { "Full" }}</button>
                            <button class="btn ghost" on:click=move |_| lightbox.set(Some(((i + 1) % n, k)))>"Next ›"</button>
                            <button class="icon-btn" on:click=move |_| lightbox.set(None)><Icon name="x" /></button>
                        </div>
                    </div>
                    <img src=url(&f, k) on:click=|ev| ev.stop_propagation() />
                </div>
            }
        })}
    }
}
