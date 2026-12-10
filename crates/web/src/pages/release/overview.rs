use common::{format_duration, Job, RenameFolderRequest, Tracker, Version};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;

use super::rctx;
use crate::api;
use crate::components::{Icon, IssueList};
use crate::ctx;

fn row(label: &'static str, value: Option<String>) -> impl IntoView {
    view! {
        <div class="kv-row">
            <span class="kv-label">{label}</span>
            {match value.filter(|v| !v.is_empty()) {
                Some(v) => view! { <span class="kv-value">{v}</span> }.into_any(),
                None => view! { <span class="kv-value muted">"—"</span> }.into_any(),
            }}
        </div>
    }
}

#[component]
pub fn OverviewTab() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let navigate = use_navigate();
    let folder_name = RwSignal::new(String::new());
    Effect::new(move |_| {
        if let Some(s) = rc.with_detail(|d| d.suggested_folder_name.clone()) {
            folder_name.set(s);
        }
    });

    let start_job = move |path: &'static str, body: serde_json::Value, msg: &'static str| {
        let id = rc.id.get_untracked();
        spawn_local(async move {
            match api::post::<_, Job>(&format!("/api/releases/{id}/{path}"), &body).await {
                Ok(j) => {
                    app.upsert_job(j);
                    app.ok(msg);
                }
                Err(e) => app.err(e),
            }
        });
    };

    let rename = move |_| {
        let id = rc.id.get_untracked();
        let name = folder_name.get_untracked();
        let navigate = navigate.clone();
        spawn_local(async move {
            match api::post::<_, serde_json::Value>(&format!("/api/releases/{id}/rename-folder"), &RenameFolderRequest { name }).await {
                Ok(v) => {
                    app.ok("Folder renamed");
                    if let Some(new_id) = v["id"].as_str() {
                        navigate(&format!("/release/{new_id}"), Default::default());
                    }
                }
                Err(e) => app.err(e),
            }
        });
    };

    let t16 = RwSignal::new(true);
    let t320 = RwSignal::new(true);
    let tv0 = RwSignal::new(true);
    let torrent_tracker = RwSignal::new("Ops".to_string());

    view! {
        {move || rc.with_detail(|d| {
            let info = d.info.clone();
            let tracks = d.tracks.clone();
            let issues = d.summary.issues.clone();
            let is24 = d.info.bit_depth > 16;
            view! {
                <div class="grid-2 wide-left">
                    <section class="card">
                        <div class="card-head"><h2>"Tracklist"</h2><span class="muted small">"from local tags"</span></div>
                        <table class="table compact">
                            <thead><tr><th class="num">"#"</th><th>"Title"</th><th>"Artist"</th><th class="right">"Length"</th><th class="right">"Format"</th></tr></thead>
                            <tbody>
                                {tracks.into_iter().map(|t| view! {
                                    <tr>
                                        <td class="num muted">{match (t.disc, t.track) { (Some(d), Some(n)) if d > 1 => format!("{d}-{n}"), (_, Some(n)) => n.to_string(), _ => "?".into() }}</td>
                                        <td><div class="strong">{t.title.clone()}</div><div class="muted small mono truncate">{t.file_name.clone()}</div></td>
                                        <td class="muted">{t.artist.clone()}</td>
                                        <td class="right mono">{format_duration(t.duration_secs)}</td>
                                        <td class="right muted small nowrap">{format!("{} {}bit/{:.1}k", t.format, t.bit_depth.unwrap_or(0), t.sample_rate.unwrap_or(0) as f64 / 1000.0)}</td>
                                    </tr>
                                }).collect_view()}
                            </tbody>
                        </table>
                    </section>
                    <div class="stack">
                        <section class="card">
                            <div class="card-head"><h2>"Checks"</h2></div>
                            <IssueList issues=issues />
                        </section>
                        <section class="card">
                            <div class="card-head"><h2>"Metadata"</h2><a class="link small" href=move || format!("/release/{}?tab=tags", rc.id.get())>"Edit tags"<Icon name="chevron" size=14 /></a></div>
                            {row("Artists", Some(info.artists.join(" · ")))}
                            {row("Album", Some(info.album.clone()))}
                            {row("Date", info.date.clone())}
                            {row("Label", info.label.clone())}
                            {row("Catalog #", info.catalog_number.clone())}
                            {row("Barcode", info.barcode.clone())}
                            {row("MusicBrainz", info.musicbrainz_album_id.clone())}
                            {row("Genres", Some(info.raw_genres.join(", ")))}
                            {row("Tracker tags", Some(info.tracker_tags.join(", ")))}
                            {row("Release type", Some(info.release_type.label().to_string()))}
                        </section>
                    </div>
                </div>

                <section class="card">
                    <div class="card-head"><h2>"Tools"</h2><span class="muted small">"Each runs as a background job"</span></div>
                    <div class="tools-grid">
                        <div class="tool-card">
                            <div class="tool-title"><Icon name="wave" />"Spectrograms"</div>
                            <p class="muted small">"Generate full and zoomed spectrograms for every track."</p>
                            <div class="row gap">
                                <button class="btn" on:click=move |_| start_job("spectrograms", serde_json::json!({"force": false}), "Spectrogram job started")>"Generate"</button>
                                <button class="btn ghost" on:click=move |_| start_job("spectrograms", serde_json::json!({"force": true}), "Regenerating spectrograms")>"Regenerate"</button>
                            </div>
                        </div>
                        <div class="tool-card">
                            <div class="tool-title"><Icon name="shield" />"Verify FLAC"</div>
                            <p class="muted small">"Runs flac -t on every file and sets missing MD5 signatures."</p>
                            <button class="btn" on:click=move |_| start_job("verify", serde_json::json!({}), "Verification started")>"Verify"</button>
                        </div>
                        <div class="tool-card">
                            <div class="tool-title"><Icon name="zap" />"Transcode"</div>
                            <div class="row gap wrap">
                                {is24.then(|| view! { <label class="check"><input type="checkbox" prop:checked=move || t16.get() on:change=move |ev| t16.set(event_target_checked(&ev)) />"FLAC 16"</label> })}
                                <label class="check"><input type="checkbox" prop:checked=move || t320.get() on:change=move |ev| t320.set(event_target_checked(&ev)) />"MP3 320"</label>
                                <label class="check"><input type="checkbox" prop:checked=move || tv0.get() on:change=move |ev| tv0.set(event_target_checked(&ev)) />"MP3 V0"</label>
                            </div>
                            <button class="btn" on:click=move |_| {
                                let mut v = vec![];
                                if is24 && t16.get() { v.push(Version::Flac16) }
                                if t320.get() { v.push(Version::Mp3320) }
                                if tv0.get() { v.push(Version::Mp3V0) }
                                start_job("transcode", serde_json::json!({ "versions": v }), "Transcode started")
                            }>"Transcode"</button>
                        </div>
                        <div class="tool-card">
                            <div class="tool-title"><Icon name="file" />"Create torrent"</div>
                            <select class="input" on:change=move |ev| torrent_tracker.set(event_target_value(&ev))>
                                <option value="Ops">"OPS"</option>
                                <option value="Red">"RED"</option>
                                <option value="Both">"Both"</option>
                            </select>
                            <button class="btn" on:click=move |_| {
                                let t: Tracker = serde_json::from_value(serde_json::Value::String(torrent_tracker.get())).unwrap_or_default();
                                start_job("torrent", serde_json::json!({ "tracker": t }), "Torrent job started")
                            }>"Create .torrent"</button>
                        </div>
                    </div>
                </section>
            }
        })}

        <section class="card">
            <div class="card-head"><h2>"Folder name"</h2><span class="muted small">"Suggested from your folder template"</span></div>
            <div class="row gap">
                <input class="input grow mono" prop:value=move || folder_name.get() on:input=move |ev| folder_name.set(event_target_value(&ev)) />
                <button class="btn" on:click=rename><Icon name="edit" />"Rename folder"</button>
            </div>
            <p class="muted small mt">{move || format!("{} characters (trackers limit full paths to 180)", folder_name.get().chars().count())}</p>
        </section>
    }
}
