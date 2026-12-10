//! The upload form — replaces upbeat's interactive terminal prompts.

use common::{CoverSource, ImageHost, Job, ReleaseType, Tracker, UploadMetadata, UploadRequest, Version, VersionPlan};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;

use super::{rctx, reviewed_key, storage};
use crate::api;
use crate::components::{Icon, Toggle};
use crate::ctx;

const MEDIA: [&str; 9] = ["WEB", "CD", "Vinyl", "DVD", "Blu-Ray", "Cassette", "SACD", "Soundboard", "DAT"];

/// Very small BBCode → HTML renderer for the description preview (escapes everything first).
fn bbcode_html(src: &str) -> String {
    let mut s = src.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    for (a, b) in [("[b]", "<b>"), ("[/b]", "</b>"), ("[i]", "<i>"), ("[/i]", "</i>"), ("[u]", "<u>"), ("[/u]", "</u>"), ("[/size]", "</span>"), ("[/url]", "</a>")] {
        s = s.replace(a, b);
    }
    // [size=N]
    while let Some(start) = s.find("[size=") {
        let Some(end) = s[start..].find(']') else { break };
        let n: u32 = s[start + 6..start + end].parse().unwrap_or(2);
        s.replace_range(start..start + end + 1, &format!("<span style=\"font-size:{}em\">", 0.8 + n as f32 * 0.15));
    }
    // [url=...]
    while let Some(start) = s.find("[url=") {
        let Some(end) = s[start..].find(']') else { break };
        let href = s[start + 5..start + end].to_string();
        let safe = if href.starts_with("http://") || href.starts_with("https://") { href } else { "#".into() };
        s.replace_range(start..start + end + 1, &format!("<a href=\"{safe}\" target=\"_blank\" rel=\"noopener\">"));
    }
    s.replace('\n', "<br>")
}

#[component]
pub fn UploadTab() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let navigate = use_navigate();
    let settings = app.settings.get_untracked().unwrap_or_default();

    let tracker = RwSignal::new(settings.default_tracker);
    let image_host = RwSignal::new(settings.default_image_host);
    let cover_source = RwSignal::new(CoverSource::Local);
    let cover_url = RwSignal::new(String::new());
    let rename = RwSignal::new(settings.rename_folder);
    let verify = RwSignal::new(settings.verify_flac);
    let copy_out = RwSignal::new(settings.move_to_output);
    let dry_run = RwSignal::new(settings.dry_run);

    let artists = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let year = RwSignal::new(String::new());
    let release_type = RwSignal::new(ReleaseType::Album);
    let media = RwSignal::new("WEB".to_string());
    let label = RwSignal::new(String::new());
    let catno = RwSignal::new(String::new());
    let tags = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let preview = RwSignal::new(false);
    let submitting = RwSignal::new(false);

    // version plan: (version, create, upload)
    let plan: Vec<(Version, RwSignal<bool>, RwSignal<bool>)> = Version::ALL
        .iter()
        .map(|v| {
            let create = match v {
                Version::Flac24 => true,
                Version::Flac16 => settings.transcode_16bit_flac,
                Version::Mp3320 => settings.transcode_320,
                Version::Mp3V0 => settings.transcode_v0,
            };
            let upload = match v {
                Version::Flac24 => !settings.skip_flac24_upload,
                Version::Flac16 => !settings.skip_flac16_upload,
                _ => true,
            };
            (*v, RwSignal::new(create), RwSignal::new(upload))
        })
        .collect();
    let plan = StoredValue::new(plan);

    let is24 = Memo::new(move |_| rc.with_detail(|d| d.info.bit_depth > 16).unwrap_or(false));
    let has_barcode = Memo::new(move |_| rc.with_detail(|d| d.info.barcode.is_some()).unwrap_or(false));
    let errors = Memo::new(move |_| rc.with_detail(|d| d.summary.issues.iter().filter(|i| i.level == common::Level::Error).count()).unwrap_or(0));

    // Prefill from the release's tags once.
    let filled = RwSignal::new(false);
    Effect::new(move |_| {
        if filled.get_untracked() {
            return;
        }
        rc.with_detail(|d| {
            let i = &d.info;
            artists.set(i.artists.join("\n"));
            title.set(i.album.clone());
            year.set(i.year.map(|y| y.to_string()).unwrap_or_default());
            release_type.set(i.release_type);
            media.set(i.media.clone());
            label.set(i.label.clone().unwrap_or_default());
            catno.set(i.catalog_number.clone().or(i.barcode.clone()).unwrap_or_default());
            tags.set(i.tracker_tags.join(", "));
            description.set(d.description.clone());
            filled.set(true);
        });
    });

    let folder = Memo::new(move |_| rc.with_detail(|d| d.summary.folder_name.clone()).unwrap_or_default());
    let reviewed = RwSignal::new(false);
    Effect::new(move |_| {
        let key = reviewed_key(&folder.get());
        reviewed.set(storage().and_then(|s| s.get_item(&key).ok().flatten()).is_some());
    });

    let submit = move |_| {
        let src = if is24.get_untracked() { Version::Flac24 } else { Version::Flac16 };
        let versions: Vec<VersionPlan> = plan.with_value(|p| {
            p.iter()
                .filter(|(v, _, _)| !(*v == Version::Flac24 && src == Version::Flac16))
                .map(|(v, c, u)| VersionPlan { version: *v, create: *v == src || c.get_untracked(), upload: u.get_untracked() })
                .collect()
        });
        let req = UploadRequest {
            tracker: tracker.get_untracked(),
            image_host: image_host.get_untracked(),
            cover_source: cover_source.get_untracked(),
            cover_url: cover_url.get_untracked(),
            versions,
            rename_folder: rename.get_untracked(),
            move_to_output: copy_out.get_untracked(),
            verify_flac: verify.get_untracked(),
            dry_run: dry_run.get_untracked(),
            metadata: UploadMetadata {
                artists: artists.get_untracked().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
                title: title.get_untracked(),
                year: year.get_untracked().trim().parse().unwrap_or(0),
                release_type: release_type.get_untracked(),
                media: media.get_untracked(),
                label: label.get_untracked(),
                catalog_number: catno.get_untracked(),
                tags: tags.get_untracked(),
                description: description.get_untracked(),
            },
        };
        let id = rc.id.get_untracked();
        let navigate = navigate.clone();
        submitting.set(true);
        spawn_local(async move {
            match api::post::<_, Job>(&format!("/api/releases/{id}/upload"), &req).await {
                Ok(job) => {
                    app.upsert_job(job.clone());
                    app.ok(if req.dry_run { "Dry run started" } else { "Upload started" });
                    navigate(&format!("/jobs/{}", job.id), Default::default());
                }
                Err(e) => app.err(e),
            }
            submitting.set(false);
        });
    };

    let text = |sig: RwSignal<String>, placeholder: &'static str| {
        view! { <input class="input" placeholder=placeholder prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev)) /> }
    };

    view! {
        <div class="grid-2 wide-left">
            <div class="stack">
                <section class="card">
                    <div class="card-head"><h2>"Release details"</h2><span class="muted small">"Pre-filled from tags — edits here only affect the upload"</span></div>
                    <div class="form-grid">
                        <label class="field span-2">
                            <span>"Title"</span>
                            {text(title, "Album title")}
                        </label>
                        <label class="field">
                            <span>"Artists " <span class="muted small">"(one per line)"</span></span>
                            <textarea class="input" rows=3 prop:value=move || artists.get() on:input=move |ev| artists.set(event_target_value(&ev)) />
                        </label>
                        <div class="stack-s">
                            <label class="field"><span>"Year"</span>{text(year, "2024")}</label>
                            <label class="field">
                                <span>"Release type"</span>
                                <select class="input" on:change=move |ev| if let Some(r) = ReleaseType::from_label(&event_target_value(&ev)) { release_type.set(r) }>
                                    {ReleaseType::ALL.iter().map(|r| view! { <option value=r.label() selected=move || release_type.get() == *r>{r.label()}</option> }).collect_view()}
                                </select>
                            </label>
                        </div>
                        <label class="field">
                            <span>"Media"</span>
                            <select class="input" on:change=move |ev| media.set(event_target_value(&ev))>
                                {MEDIA.iter().map(|m| view! { <option value=*m selected=move || media.get() == *m>{*m}</option> }).collect_view()}
                            </select>
                        </label>
                        <label class="field"><span>"Record label"</span>{text(label, "Label (blank for none)")}</label>
                        <label class="field"><span>"Catalog number"</span>{text(catno, "Catalog number or barcode")}</label>
                        <label class="field"><span>"Tags"</span>{text(tags, "indie.rock, shoegaze")}</label>
                    </div>
                </section>

                <section class="card">
                    <div class="card-head">
                        <h2>"Description"</h2>
                        <div class="tabs inline">
                            <button class=move || if !preview.get() { "tab active" } else { "tab" } on:click=move |_| preview.set(false)>"BBCode"</button>
                            <button class=move || if preview.get() { "tab active" } else { "tab" } on:click=move |_| preview.set(true)>"Preview"</button>
                        </div>
                    </div>
                    <Show when=move || preview.get() fallback=move || view! {
                        <textarea class="input mono desc" rows=16 prop:value=move || description.get() on:input=move |ev| description.set(event_target_value(&ev)) />
                    }>
                        <div class="bbcode" inner_html=move || bbcode_html(&description.get())></div>
                    </Show>
                    <p class="muted small mt">"Generated from local tags and durations — no MusicBrainz lookup is made."</p>
                </section>
            </div>

            <div class="stack">
                <section class="card">
                    <div class="card-head"><h2>"Destination"</h2></div>
                    <div class="seg">
                        {[Tracker::Ops, Tracker::Red, Tracker::Both].into_iter().map(|t| view! {
                            <button class=move || if tracker.get() == t { "seg-btn active" } else { "seg-btn" } on:click=move |_| tracker.set(t)>{t.label()}</button>
                        }).collect_view()}
                    </div>

                    <h3 class="sub">"Versions"</h3>
                    <table class="table compact plan">
                        <thead><tr><th>"Version"</th><th class="center">"Create"</th><th class="center">"Upload"</th></tr></thead>
                        <tbody>
                            {move || {
                                let hi = is24.get();
                                plan.with_value(|p| p.iter().filter(|(v, _, _)| hi || *v != Version::Flac24).map(|(v, c, u)| {
                                    let (v, c, u) = (*v, *c, *u);
                                    let source = (hi && v == Version::Flac24) || (!hi && v == Version::Flac16);
                                    view! {
                                        <tr>
                                            <td>{v.label()}{source.then(|| view! { <span class="pill neutral ml">"source"</span> })}</td>
                                            <td class="center">
                                                <input type="checkbox" disabled=source prop:checked=move || source || c.get() on:change=move |ev| c.set(event_target_checked(&ev)) />
                                            </td>
                                            <td class="center">
                                                <input type="checkbox" disabled=move || !(source || c.get()) prop:checked=move || u.get() && (source || c.get()) on:change=move |ev| u.set(event_target_checked(&ev)) />
                                            </td>
                                        </tr>
                                    }
                                }).collect_view())
                            }}
                        </tbody>
                    </table>

                    <h3 class="sub">"Cover image"</h3>
                    <div class="seg">
                        {[ImageHost::Ptpimg, ImageHost::Imgbb, ImageHost::None].into_iter().map(|h| view! {
                            <button class=move || if image_host.get() == h { "seg-btn active" } else { "seg-btn" } on:click=move |_| image_host.set(h)>{h.label()}</button>
                        }).collect_view()}
                    </div>
                    <div class="radio-list">
                        <label class="check"><input type="radio" name="cover" prop:checked=move || cover_source.get() == CoverSource::Local on:change=move |_| cover_source.set(CoverSource::Local) />"Local cover file"</label>
                        <label class="check" class:disabled=move || !has_barcode.get()>
                            <input type="radio" name="cover" disabled=move || !has_barcode.get() prop:checked=move || cover_source.get() == CoverSource::HiRes on:change=move |_| cover_source.set(CoverSource::HiRes) />
                            "Hi-res Apple Music artwork (looked up by barcode at upload time)"
                        </label>
                        <label class="check"><input type="radio" name="cover" prop:checked=move || cover_source.get() == CoverSource::Url on:change=move |_| cover_source.set(CoverSource::Url) />"Image URL"</label>
                        <Show when=move || cover_source.get() == CoverSource::Url>
                            {text(cover_url, "https://…")}
                        </Show>
                    </div>
                </section>

                <section class="card">
                    <div class="card-head"><h2>"Steps"</h2></div>
                    <div class="stack-s">
                        <Toggle label="Verify FLAC files" checked=verify hint="flac -t, fixes unset MD5 signatures" />
                        <Toggle label="Rename folder" checked=rename hint="Apply the folder template before creating torrents" />
                        <Toggle label="Copy to output folder" checked=copy_out hint="Release folders and .torrent files" />
                        <Toggle label="Dry run" checked=dry_run hint="Build everything locally, send nothing" />
                    </div>
                </section>

                <section class="card submit-card" class:live=move || !dry_run.get()>
                    <label class="check reviewed" class:on=move || reviewed.get()>
                        <input type="checkbox" prop:checked=move || reviewed.get() on:change=move |ev| {
                            let v = event_target_checked(&ev);
                            reviewed.set(v);
                            if let Some(s) = storage() {
                                let key = reviewed_key(&folder.get_untracked());
                                let _ = if v { s.set_item(&key, "1") } else { s.remove_item(&key) };
                            }
                        } />
                        "I've checked the spectrograms"
                    </label>
                    <a class="link small" href=move || format!("/release/{}?tab=spectrograms", rc.id.get())>"Open spectrograms"<Icon name="chevron" size=14 /></a>
                    <Show when=move || { errors.get() > 0 }>
                        <div class="issue warn"><Icon name="alert" />{move || format!("This release has {} unresolved error(s) — see Overview.", errors.get())}</div>
                    </Show>
                    <Show when=move || !dry_run.get()>
                        <div class="issue info"><Icon name="info" />"Live mode: this will contact the image host and the selected tracker(s)."</div>
                    </Show>
                    <button class=move || if dry_run.get() { "btn primary big" } else { "btn danger big" }
                        disabled=move || !reviewed.get() || submitting.get()
                        on:click=submit>
                        <Icon name="upload" />
                        {move || if dry_run.get() { format!("Dry run → {}", tracker.get().label()) } else { format!("Upload to {}", tracker.get().label()) }}
                    </button>
                </section>
            </div>
        </div>
    }
}
