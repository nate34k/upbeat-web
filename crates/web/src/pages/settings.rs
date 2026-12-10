use common::{ImageHost, Job, Settings, Tracker, DEFAULT_FOLDER_TEMPLATE};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::Icon;
use crate::{api, apply_theme, ctx};

type GetS = fn(&Settings) -> String;
type SetS = fn(&mut Settings, String);
type GetBo = fn(&Settings) -> bool;
type SetBo = fn(&mut Settings, bool);

#[component]
pub fn SettingsPage() -> impl IntoView {
    let app = ctx();
    let draft = RwSignal::new(None::<Settings>);
    let saved = RwSignal::new(None::<Settings>);
    let saving = RwSignal::new(false);

    spawn_local(async move {
        match api::get::<Settings>("/api/settings").await {
            Ok(s) => {
                draft.set(Some(s.clone()));
                saved.set(Some(s));
            }
            Err(e) => app.err(e),
        }
    });
    let dirty = move || draft.get() != saved.get();

    let save = move |_| {
        let Some(s) = draft.get_untracked() else { return };
        saving.set(true);
        spawn_local(async move {
            match api::put::<_, Settings>("/api/settings", &s).await {
                Ok(s) => {
                    apply_theme(&s.theme);
                    app.settings.set(Some(s.clone()));
                    draft.set(Some(s.clone()));
                    saved.set(Some(s));
                    app.ok("Settings saved");
                }
                Err(e) => app.err(e),
            }
            saving.set(false);
        });
    };

    let text = move |label: &'static str, hint: &'static str, get: GetS, set: SetS, secret: bool| {
        let reveal = RwSignal::new(false);
        view! {
            <label class="field">
                <span>{label}</span>
                <div class="row gap-s">
                    <input class="input grow" class:mono=secret
                        type=move || if secret && !reveal.get() { "password" } else { "text" }
                        autocomplete="off"
                        prop:value=move || draft.with(|d| d.as_ref().map(get).unwrap_or_default())
                        on:input=move |ev| { let v = event_target_value(&ev); draft.update(|d| if let Some(d) = d { set(d, v) }) } />
                    {secret.then(|| view! {
                        <button class="icon-btn" type="button" title="Show / hide" on:click=move |_| reveal.update(|r| *r = !*r)><Icon name="zoom" size=15 /></button>
                    })}
                </div>
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
            </label>
        }
    };
    let toggle = move |label: &'static str, hint: &'static str, get: GetBo, set: SetBo| {
        view! {
            <label class="toggle">
                <input type="checkbox"
                    prop:checked=move || draft.with(|d| d.as_ref().map(get).unwrap_or(false))
                    on:change=move |ev| { let v = event_target_checked(&ev); draft.update(|d| if let Some(d) = d { set(d, v) }) } />
                <span class="switch"></span>
                <span class="toggle-text"><span>{label}</span>{(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}</span>
            </label>
        }
    };

    let install = move |_| {
        let spec = draft.with_untracked(|d| d.as_ref().map(|d| d.tidal_pip_spec.clone()).unwrap_or_default());
        spawn_local(async move {
            match api::post::<_, Job>("/api/tidal/install", &serde_json::json!({ "spec": spec })).await {
                Ok(j) => {
                    app.upsert_job(j.clone());
                    app.ok(format!("Installing tidal-dl-ng (job #{})", j.id));
                }
                Err(e) => app.err(e),
            }
        });
    };

    view! {
        <div class="page">
            <header class="page-head sticky">
                <div>
                    <h1>"Settings"</h1>
                    <p class="muted">"Stored in the app database and kept across restarts."</p>
                </div>
                <div class="row gap">
                    <button class="btn ghost" disabled=move || !dirty() on:click=move |_| draft.set(saved.get_untracked())>"Discard"</button>
                    <button class="btn primary" disabled=move || !dirty() || saving.get() on:click=save><Icon name="save" />"Save settings"</button>
                </div>
            </header>
            <Show when=move || draft.with(|d| d.is_some()) fallback=|| view! { <div class="empty">"Loading…"</div> }>
                <div class="settings-grid">
                    <section class="card">
                        <div class="card-head"><h2><Icon name="folder" />" Folders"</h2></div>
                        {text("Inbox", "Release folders waiting to be processed", |s| s.inbox_dir.clone(), |s, v| s.inbox_dir = v, false)}
                        {text("Output", "Processed releases and .torrent files are copied here", |s| s.output_dir.clone(), |s, v| s.output_dir = v, false)}
                        {text("Torrent watch folder", "Optional: a copy of each .torrent goes here (for your client)", |s| s.watch_dir.clone(), |s, v| s.watch_dir = v, false)}
                        {text("Folder template", "{artist} {album} {year} {version} {format} {sample_rate} {media} {label} {catno}; {{ }} for literal braces", |s| s.folder_template.clone(), |s, v| s.folder_template = v, false)}
                        <button class="link small" on:click=move |_| draft.update(|d| if let Some(d) = d { d.folder_template = DEFAULT_FOLDER_TEMPLATE.into() })>"Reset template to upbeat default"</button>
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><span class="tracker ops">"OPS"</span>" Orpheus"</h2></div>
                        {text("Site URL", "", |s| s.ops_url.clone(), |s, v| s.ops_url = v, false)}
                        {text("API key", "", |s| s.ops_api_key.clone(), |s, v| s.ops_api_key = v, true)}
                        {text("Passkey", "", |s| s.ops_passkey.clone(), |s, v| s.ops_passkey = v, true)}
                        {text("Announce URL", "{passkey} is replaced", |s| s.ops_announce.clone(), |s, v| s.ops_announce = v, false)}
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><span class="tracker red">"RED"</span>" Redacted"</h2></div>
                        {text("Site URL", "", |s| s.red_url.clone(), |s, v| s.red_url = v, false)}
                        {text("API key", "", |s| s.red_api_key.clone(), |s, v| s.red_api_key = v, true)}
                        {text("Passkey", "", |s| s.red_passkey.clone(), |s, v| s.red_passkey = v, true)}
                        {text("Announce URL", "{passkey} is replaced", |s| s.red_announce.clone(), |s, v| s.red_announce = v, false)}
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><Icon name="image" />" Image hosts"</h2></div>
                        {text("PTPImg API key", "", |s| s.ptpimg_key.clone(), |s, v| s.ptpimg_key = v, true)}
                        {text("ImgBB API key", "", |s| s.imgbb_key.clone(), |s, v| s.imgbb_key = v, true)}
                        <label class="field">
                            <span>"Default image host"</span>
                            <select class="input" on:change=move |ev| {
                                let h = match event_target_value(&ev).as_str() { "Imgbb" => ImageHost::Imgbb, "None" => ImageHost::None, _ => ImageHost::Ptpimg };
                                draft.update(|d| if let Some(d) = d { d.default_image_host = h });
                            }>
                                {[ImageHost::Ptpimg, ImageHost::Imgbb, ImageHost::None].into_iter().map(|h| view! {
                                    <option value=format!("{h:?}") selected=move || draft.with(|d| d.as_ref().map(|d| d.default_image_host == h).unwrap_or(false))>{h.label()}</option>
                                }).collect_view()}
                            </select>
                        </label>
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><Icon name="zap" />" Processing defaults"</h2></div>
                        <div class="stack-s">
                            {toggle("Create FLAC 16-bit from 24-bit", "", |s| s.transcode_16bit_flac, |s, v| s.transcode_16bit_flac = v)}
                            {toggle("Create MP3 320", "", |s| s.transcode_320, |s, v| s.transcode_320 = v)}
                            {toggle("Create MP3 V0", "", |s| s.transcode_v0, |s, v| s.transcode_v0 = v)}
                            {toggle("Skip uploading FLAC 16-bit", "Still created, just not uploaded", |s| s.skip_flac16_upload, |s, v| s.skip_flac16_upload = v)}
                            {toggle("Skip uploading FLAC 24-bit", "", |s| s.skip_flac24_upload, |s, v| s.skip_flac24_upload = v)}
                            {toggle("Verify FLAC before upload", "", |s| s.verify_flac, |s, v| s.verify_flac = v)}
                            {toggle("Rename folder before upload", "", |s| s.rename_folder, |s, v| s.rename_folder = v)}
                            {toggle("Copy to output after upload", "", |s| s.move_to_output, |s, v| s.move_to_output = v)}
                            {toggle("Dry run by default", "Nothing leaves the machine until you switch this off for an upload", |s| s.dry_run, |s, v| s.dry_run = v)}
                        </div>
                        <label class="field mt">
                            <span>"Default tracker"</span>
                            <select class="input" on:change=move |ev| {
                                let t = match event_target_value(&ev).as_str() { "Red" => Tracker::Red, "Both" => Tracker::Both, _ => Tracker::Ops };
                                draft.update(|d| if let Some(d) = d { d.default_tracker = t });
                            }>
                                {[Tracker::Ops, Tracker::Red, Tracker::Both].into_iter().map(|t| view! {
                                    <option value=format!("{t:?}") selected=move || draft.with(|d| d.as_ref().map(|d| d.default_tracker == t).unwrap_or(false))>{t.label()}</option>
                                }).collect_view()}
                            </select>
                        </label>
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><Icon name="wave" />" Spectrograms & jobs"</h2></div>
                        {text("Zoom start", "Position of the zoomed spectrogram (m:ss)", |s| s.spectrogram_zoom_start.clone(), |s, v| s.spectrogram_zoom_start = v, false)}
                        {text("Zoom length", "Length of the zoomed window (m:ss)", |s| s.spectrogram_zoom_duration.clone(), |s, v| s.spectrogram_zoom_duration = v, false)}
                        {text("Concurrent jobs", "How many jobs may run at once (each job is itself parallel per track)",
                            |s| s.max_concurrent_jobs.to_string(), |s, v| s.max_concurrent_jobs = v.trim().parse().unwrap_or(s.max_concurrent_jobs), false)}
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><Icon name="terminal" />" tidal-dl-ng"</h2></div>
                        {text("Download folder", "Used as the working directory; set it in tidal-dl-ng with the button on the tidal page", |s| s.tidal_download_dir.clone(), |s, v| s.tidal_download_dir = v, false)}
                        {text("pip package spec", "pip spec for tidal-dl-ng (needs Python 3.12) — git URL, wheel path or mirror", |s| s.tidal_pip_spec.clone(), |s, v| s.tidal_pip_spec = v, false)}
                        <button class="btn" on:click=install><Icon name="download" />"Install / update"</button>
                    </section>

                    <section class="card">
                        <div class="card-head"><h2><Icon name="settings" />" Appearance"</h2></div>
                        <div class="seg">
                            {["dark", "light"].into_iter().map(|t| view! {
                                <button class=move || if draft.with(|d| d.as_ref().map(|d| d.theme == t).unwrap_or(false)) { "seg-btn active" } else { "seg-btn" }
                                    on:click=move |_| { apply_theme(t); draft.update(|d| if let Some(d) = d { d.theme = t.into() }) }>
                                    {if t == "dark" { "Dark" } else { "Light" }}
                                </button>
                            }).collect_view()}
                        </div>
                    </section>
                </div>
            </Show>
        </div>
    }
}
