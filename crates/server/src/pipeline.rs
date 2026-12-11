//! The "process & upload" pipeline — the web equivalent of upbeat's main loop.
//! Interactive prompts from the CLI are replaced by the `UploadRequest` the
//! user fills in on the release page.

use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use common::{CoverSource, Event, ImageHost, Level, Tracker, UploadRecord, UploadRequest, Version};

use crate::audio;
use crate::db::now;
use crate::jobs::JobCtx;
use crate::library::{self, release_id};
use crate::remote;
use crate::state::Shared;
use crate::torrent;

pub async fn run_upload(ctx: JobCtx, state: Shared, folder: String, req: UploadRequest) -> Result<()> {
    let settings = state.settings();
    let inbox = PathBuf::from(&settings.inbox_dir);
    let mut dir = inbox.join(&folder);
    let meta = req.metadata.clone();
    let dry = req.dry_run;

    ctx.info(format!(
        "Processing {} — {}{}",
        meta.artists.join(", "),
        meta.title,
        if dry { " (DRY RUN — nothing will be sent anywhere)" } else { "" }
    ));

    // ---- validation -------------------------------------------------------
    if meta.artists.iter().all(|a| a.trim().is_empty()) {
        bail!("at least one artist is required");
    }
    if meta.title.trim().is_empty() || meta.year <= 0 {
        bail!("title and year are required");
    }
    if meta.tags.trim().is_empty() {
        bail!("at least one tag is required by OPS and RED");
    }
    if !dry {
        for t in req.tracker.expand() {
            let (key, pass) = match t {
                Tracker::Red => (&settings.red_api_key, &settings.red_passkey),
                _ => (&settings.ops_api_key, &settings.ops_passkey),
            };
            if key.trim().is_empty() || pass.trim().is_empty() {
                bail!("{} API key / passkey missing — set them in Settings", t.label());
            }
        }
        match req.image_host {
            ImageHost::Ptpimg if settings.ptpimg_key.trim().is_empty() => bail!("PTPImg API key missing"),
            ImageHost::Imgbb if settings.imgbb_key.trim().is_empty() => bail!("ImgBB API key missing"),
            _ => {}
        }
    }

    let detail = {
        let (lib, d, r, tpl) = (state.library.clone(), dir.clone(), folder.clone(), settings.folder_template.clone());
        tokio::task::spawn_blocking(move || lib.analyse(&d, &r, &tpl)).await??
    };
    for i in &detail.summary.issues {
        match i.level {
            Level::Error => ctx.warn(format!("Issue: {}", i.message)),
            Level::Warning => ctx.warn(format!("Warning: {}", i.message)),
            Level::Info => {}
        }
    }
    if !detail.files.iter().any(|f| f.kind == "audio" && f.name.to_lowercase().ends_with(".flac")) {
        bail!("no FLAC files found in the release folder");
    }

    // ---- verify ------------------------------------------------------------
    if req.verify_flac {
        ctx.progress(0.02, "Verifying FLAC integrity");
        audio::verify_flacs(&ctx, &dir, 0.02, 0.13).await?;
    }
    ctx.check_cancelled()?;

    // ---- rename --------------------------------------------------------------
    let src_version = library::source_version(detail.info.bit_depth);
    if req.rename_folder {
        let mut info = detail.info.clone();
        info.artists = meta.artists.clone();
        info.album = meta.title.clone();
        info.year = Some(meta.year);
        let name = library::folder_name(&settings.folder_template, &info, src_version, detail.info.sample_rate);
        if dir.file_name().map(|n| n.to_string_lossy() != name.as_str()).unwrap_or(true) {
            ctx.progress(0.16, "Renaming folder");
            let d = dir.clone();
            let new_dir = tokio::task::spawn_blocking(move || library::rename_release(&d, &name)).await??;
            ctx.info(format!("Renamed folder to {}", new_dir.file_name().unwrap().to_string_lossy()));
            state.library.invalidate(&folder);
            dir = new_dir;
            ctx.set_release(release_id(&library::rel_path(&inbox, &dir)));
            ctx.emit(Event::ReleasesChanged);
        }
    }

    // ---- transcodes ----------------------------------------------------------
    let mut versions: Vec<(Version, PathBuf, bool)> = Vec::new();
    let src_upload = req.versions.iter().find(|p| p.version == src_version).map(|p| p.upload).unwrap_or(true);
    versions.push((src_version, dir.clone(), src_upload));
    let todo: Vec<_> = req
        .versions
        .iter()
        .filter(|p| p.create && p.version != src_version && !(p.version == Version::Flac24 && src_version == Version::Flac16))
        .cloned()
        .collect();
    for (i, plan) in todo.iter().enumerate() {
        ctx.check_cancelled()?;
        let span = 0.4 / todo.len().max(1) as f32;
        let base = 0.2 + span * i as f32;
        ctx.progress(base, format!("Transcoding {}", plan.version.label()));
        match audio::transcode(&ctx, &dir, plan.version, src_version, detail.info.sample_rate, base, span).await {
            Ok(out) => versions.push((plan.version, out, plan.upload)),
            Err(e) if ctx.cancel.is_cancelled() => return Err(e),
            Err(e) => ctx.error(format!("Transcode to {} failed, skipping this version: {e:#}", plan.version.label())),
        }
    }
    ctx.emit(Event::ReleasesChanged);

    // ---- cover -------------------------------------------------------------------
    ctx.progress(0.62, "Cover image");
    let cover_url: Option<String> = if dry {
        if req.image_host != ImageHost::None {
            ctx.info(format!("Dry run: would upload the cover to {}", req.image_host.label()));
        }
        (req.cover_source == CoverSource::Url && !req.cover_url.is_empty()).then(|| req.cover_url.clone())
    } else {
        upload_cover(&ctx, &state, &req, &dir, detail.info.barcode.as_deref()).await?
    };
    if let Some(u) = &cover_url {
        ctx.info(format!("Cover URL: {u}"));
    }

    // ---- torrents & uploads ---------------------------------------------------------
    let torrents_dir = state.data_dir.join("torrents");
    let uploads: Vec<_> = versions.iter().filter(|v| v.2).collect();
    let mut failures = 0;
    for (vi, (version, vdir, _)) in uploads.iter().enumerate() {
        ctx.check_cancelled()?;
        let vname = vdir.file_name().unwrap().to_string_lossy().to_string();
        let mut created = Vec::new();
        for tracker in req.tracker.expand() {
            let (src, passkey, announce_tpl, base_url, api_key) = match tracker {
                Tracker::Red => ("RED", &settings.red_passkey, &settings.red_announce, &settings.red_url, &settings.red_api_key),
                _ => ("OPS", &settings.ops_passkey, &settings.ops_announce, &settings.ops_url, &settings.ops_api_key),
            };
            let announce = announce_tpl.replace("{passkey}", if passkey.is_empty() { "PASSKEY" } else { passkey });
            let tpath = torrents_dir.join(format!("{vname}_{src}.torrent"));
            ctx.progress(0.65 + 0.3 * vi as f32 / uploads.len() as f32, format!("Creating {src} torrent for {}", version.label()));
            let (d, t, a, s) = (vdir.clone(), tpath.clone(), announce.clone(), src.to_string());
            tokio::task::spawn_blocking(move || torrent::create(&d, &a, &s, &t, |_| {})).await??;
            ctx.info(format!("Created {}", tpath.file_name().unwrap().to_string_lossy()));

            let form = remote::build_form(tracker, &meta, *version, cover_url.as_deref(), &tpath.file_name().unwrap().to_string_lossy());
            let mut rec = UploadRecord {
                id: 0,
                job_id: Some(ctx.id()),
                created_at: now(),
                tracker: src.into(),
                artist: meta.artists.join(", "),
                title: meta.title.clone(),
                version: version.label().into(),
                dry_run: dry,
                success: true,
                url: None,
                torrent_path: Some(tpath.display().to_string()),
                cover_url: cover_url.clone(),
                error: None,
                form: form.clone(),
            };
            if dry {
                ctx.info(format!("Dry run: would upload {} to {base_url}", version.label()));
                for (k, v) in &form {
                    if k != "album_desc" {
                        ctx.log("debug", &format!("  {k}: {v}"));
                    }
                }
            } else {
                ctx.progress(0.65 + 0.3 * vi as f32 / uploads.len() as f32, format!("Uploading {} to {src}", version.label()));
                let cfg = remote::TrackerConfig { tracker, base_url: base_url.clone(), api_key: api_key.clone() };
                match remote::upload_torrent(&cfg, &tpath, &form).await {
                    Ok(r) => {
                        ctx.info(format!("Uploaded to {src}: {}", r.url));
                        rec.url = Some(r.url);
                    }
                    Err(e) => {
                        ctx.error(format!("{src} upload of {} failed: {e:#}", version.label()));
                        rec.success = false;
                        rec.error = Some(format!("{e:#}"));
                        failures += 1;
                    }
                }
            }
            state.db.insert_upload(&rec, &vname)?;
            ctx.emit(Event::UploadRecorded);
            created.push(tpath);
        }

        // ---- copy to output / watch folders ----
        if !dry {
            if req.move_to_output && !settings.output_dir.trim().is_empty() {
                let out = PathBuf::from(&settings.output_dir);
                let dest = out.join(&vname);
                if dest.exists() {
                    ctx.warn(format!("{} already exists in the output folder, not copying", vname));
                } else {
                    ctx.progress(0.96, format!("Copying {} to output", version.label()));
                    let (s, d) = (vdir.clone(), dest.clone());
                    tokio::task::spawn_blocking(move || audio::copy_dir(&s, &d)).await??;
                    ctx.info(format!("Copied to {}", dest.display()));
                }
                for t in &created {
                    tokio::fs::copy(t, out.join(t.file_name().unwrap())).await?;
                }
            }
            if !settings.watch_dir.trim().is_empty() {
                for t in &created {
                    let w = PathBuf::from(&settings.watch_dir);
                    tokio::fs::create_dir_all(&w).await?;
                    tokio::fs::copy(t, w.join(t.file_name().unwrap())).await?;
                }
            }
        }
    }
    for (version, _, upload) in &versions {
        if !upload {
            ctx.info(format!("Skipped uploading {} (disabled in plan)", version.label()));
        }
    }
    ctx.emit(Event::ReleasesChanged);
    if failures > 0 {
        bail!("{failures} upload(s) failed — see the log");
    }
    Ok(())
}

async fn upload_cover(ctx: &JobCtx, state: &Shared, req: &UploadRequest, dir: &std::path::Path, barcode: Option<&str>) -> Result<Option<String>> {
    let s = state.settings();
    let source_url = match req.cover_source {
        CoverSource::Local => None,
        CoverSource::Url => Some(req.cover_url.trim().to_string()).filter(|u| !u.is_empty()),
        CoverSource::HiRes => {
            let bc = barcode.ok_or_else(|| anyhow!("hi-res cover requested but the release has no BARCODE tag"))?;
            ctx.info(format!("Looking up hi-res artwork for barcode {bc}"));
            Some(remote::hires_cover_url(bc).await?)
        }
    };
    match req.image_host {
        ImageHost::None => Ok(source_url),
        ImageHost::Ptpimg => {
            ctx.info("Uploading cover to PTPImg");
            let url = match source_url {
                Some(u) => remote::ptpimg_upload_url(&s.ptpimg_key, &u).await?,
                None => {
                    let p = library::cover_path(dir).ok_or_else(|| anyhow!("no local cover image to upload"))?;
                    remote::ptpimg_upload_file(&s.ptpimg_key, &p).await?
                }
            };
            Ok(Some(url))
        }
        ImageHost::Imgbb => {
            ctx.info("Uploading cover to ImgBB");
            let (bytes, name) = match source_url {
                Some(u) => (remote::download(&u).await?, "cover.jpg".to_string()),
                None => {
                    let p = library::cover_path(dir).ok_or_else(|| anyhow!("no local cover image to upload"))?;
                    (tokio::fs::read(&p).await?, p.file_name().unwrap().to_string_lossy().to_string())
                }
            };
            Ok(Some(remote::imgbb_upload(&s.imgbb_key, bytes, &name).await?))
        }
    }
}

/// Stand-alone transcode job.
pub async fn run_transcode(ctx: JobCtx, state: Shared, folder: String, versions: Vec<Version>) -> Result<()> {
    let s = state.settings();
    let dir = PathBuf::from(&s.inbox_dir).join(&folder);
    let detail = {
        let (lib, d, r, tpl) = (state.library.clone(), dir.clone(), folder.clone(), s.folder_template.clone());
        tokio::task::spawn_blocking(move || lib.analyse(&d, &r, &tpl)).await??
    };
    let src = library::source_version(detail.info.bit_depth);
    let todo: Vec<Version> = versions.into_iter().filter(|v| *v != src && *v != Version::Flac24).collect();
    if todo.is_empty() {
        bail!("nothing to transcode");
    }
    for (i, v) in todo.iter().enumerate() {
        let span = 1.0 / todo.len() as f32;
        audio::transcode(&ctx, &dir, *v, src, detail.info.sample_rate, span * i as f32, span).await?;
        ctx.emit(Event::ReleasesChanged);
    }
    Ok(())
}

/// Stand-alone torrent creation job.
pub async fn run_torrent(ctx: JobCtx, state: Shared, folder: String, tracker: Tracker) -> Result<()> {
    let s = state.settings();
    let dir = PathBuf::from(&s.inbox_dir).join(&folder);
    for t in tracker.expand() {
        let (src, passkey, tpl) = match t {
            Tracker::Red => ("RED", &s.red_passkey, &s.red_announce),
            _ => ("OPS", &s.ops_passkey, &s.ops_announce),
        };
        if passkey.trim().is_empty() {
            bail!("{src} passkey is not configured");
        }
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| folder.clone());
        let out = state.data_dir.join("torrents").join(format!("{name}_{src}.torrent"));
        let (d, o, a, sr) = (dir.clone(), out.clone(), tpl.replace("{passkey}", passkey), src.to_string());
        let c2 = ctx.clone();
        tokio::task::spawn_blocking(move || torrent::create(&d, &a, &sr, &o, |p| c2.progress(p, format!("Hashing for {sr}")))).await??;
        ctx.info(format!("Created {}", out.display()));
    }
    Ok(())
}
