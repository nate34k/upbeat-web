use common::format_bytes;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use super::rctx;
use crate::api;
use crate::components::Icon;
use crate::ctx;

#[component]
pub fn FilesTab() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let input_ref = NodeRef::<leptos::html::Input>::new();

    let delete = move |name: String| {
        let ok = web_sys::window().and_then(|w| w.confirm_with_message(&format!("Delete {name}?")).ok()).unwrap_or(false);
        if !ok {
            return;
        }
        let id = rc.id.get_untracked();
        spawn_local(async move {
            match api::post::<_, serde_json::Value>(&format!("/api/releases/{id}/files/delete"), &serde_json::json!({ "name": name })).await {
                Ok(_) => {
                    app.ok("File deleted");
                    rc.reload();
                }
                Err(e) => app.err(e),
            }
        });
    };

    let extract = move |_| {
        let id = rc.id.get_untracked();
        spawn_local(async move {
            match api::post::<_, serde_json::Value>(&format!("/api/releases/{id}/cover/extract"), &()).await {
                Ok(v) => {
                    app.ok(format!("Saved {}", v["file"].as_str().unwrap_or("cover")));
                    rc.img_rev.update(|n| *n += 1);
                    rc.reload();
                }
                Err(e) => app.err(e),
            }
        });
    };

    let upload = move |_| {
        let Some(input) = input_ref.get() else { return };
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        let id = rc.id.get_untracked();
        spawn_local(async move {
            let form = web_sys::FormData::new().unwrap();
            let _ = form.append_with_blob_and_filename("file", file.unchecked_ref(), &file.name());
            let res = gloo_net::http::Request::post(&format!("/api/releases/{id}/cover")).body(form);
            match res {
                Ok(req) => match req.send().await {
                    Ok(r) if r.ok() => {
                        app.ok("Cover replaced");
                        rc.img_rev.update(|n| *n += 1);
                        rc.reload();
                    }
                    Ok(r) => app.err(format!("Upload failed ({})", r.status())),
                    Err(e) => app.err(e.to_string()),
                },
                Err(e) => app.err(e.to_string()),
            }
        });
    };

    view! {
        <div class="grid-2 wide-left">
            <section class="card flush">
                <table class="table">
                    <thead><tr><th>"Name"</th><th>"Type"</th><th class="right">"Size"</th><th></th></tr></thead>
                    <tbody>
                        {move || rc.with_detail(|d| d.files.iter().map(|f| {
                            let name = f.name.clone();
                            // a folder holding tracks (CD1/, CD2/) is part of the release, not clutter
                            let prefix = format!("{}/", f.name);
                            let holds_audio = f.kind == "folder" && d.files.iter().any(|x| x.kind == "audio" && x.name.starts_with(&prefix));
                            let deletable = f.kind != "audio" && !holds_audio;
                            let pill = match f.kind.as_str() {
                                "audio" => "pill accent",
                                "cover" => "pill ok",
                                "unsupported" => "pill bad",
                                "folder" if holds_audio => "pill",
                                "other" | "folder" => "pill warn",
                                _ => "pill",
                            };
                            let label = if holds_audio { "disc folder".to_string() } else { f.kind.clone() };
                            view! {
                                <tr>
                                    <td class="mono small">{f.name.clone()}</td>
                                    <td><span class=pill>{label}</span></td>
                                    <td class="right muted">{(f.kind != "folder").then(|| format_bytes(f.size_bytes))}</td>
                                    <td class="right">
                                        {deletable.then(|| {
                                            let n = name.clone();
                                            view! { <button class="icon-btn danger" title="Delete" on:click=move |_| delete(n.clone())><Icon name="trash" size=15 /></button> }
                                        })}
                                    </td>
                                </tr>
                            }
                        }).collect_view())}
                    </tbody>
                </table>
            </section>
            <section class="card">
                <div class="card-head"><h2>"Cover art"</h2></div>
                <img class="cover-preview" src=move || format!("/api/releases/{}/cover?v={}", rc.id.get(), rc.img_rev.get()) onerror="this.classList.add('missing')" />
                <div class="stack-s mt">
                    <input type="file" accept="image/jpeg,image/png" node_ref=input_ref on:change=upload class="file-input" />
                    <button class="btn ghost" on:click=extract><Icon name="download" />"Extract embedded artwork"</button>
                    <p class="muted small">"Trackers expect exactly one cover.jpg or cover.png next to the audio files."</p>
                </div>
            </section>
        </div>
    }
}
