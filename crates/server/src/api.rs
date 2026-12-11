//! HTTP API (JSON + SSE + WebSocket).

use std::convert::Infallible;
use std::path::{Path as FsPath, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::*;
use futures::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use tokio_stream::wrappers::BroadcastStream;

use crate::audio::{self, SpecKind};
use crate::library::{self, folder_from_id, release_id, safe_rel_path};
use crate::pipeline;
use crate::state::Shared;
use crate::tags;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

pub struct AppError(StatusCode, String);

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        AppError(StatusCode::BAD_REQUEST, format!("{:#}", e.into()))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(ApiError { error: self.1 })).into_response()
    }
}

fn not_found(what: &str) -> AppError {
    AppError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

type ApiResult<T> = Result<Json<T>, AppError>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, AppError> {
    Ok(tokio::task::spawn_blocking(f).await.map_err(anyhow::Error::from)??)
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/stats", get(stats))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/releases", get(list_releases))
        .route("/api/releases/{id}", get(release_detail))
        .route("/api/releases/{id}/cover", get(cover).post(upload_cover))
        .route("/api/releases/{id}/cover/extract", post(extract_cover))
        .route("/api/releases/{id}/spectrogram/{kind}", get(spectrogram))
        .route("/api/releases/{id}/spectrograms", post(spectrogram_job))
        .route("/api/releases/{id}/verify", post(verify_job))
        .route("/api/releases/{id}/transcode", post(transcode_job))
        .route("/api/releases/{id}/torrent", post(torrent_job))
        .route("/api/releases/{id}/tags", post(edit_tags))
        .route("/api/releases/{id}/rename-files", post(rename_files))
        .route("/api/releases/{id}/rename-folder", post(rename_folder))
        .route("/api/releases/{id}/files/delete", post(delete_file))
        .route("/api/releases/{id}/upload", post(upload))
        .route("/api/jobs", get(list_jobs).delete(clear_jobs))
        .route("/api/jobs/{id}", get(job_detail))
        .route("/api/jobs/{id}/cancel", post(cancel_job))
        .route("/api/uploads", get(list_uploads))
        .route("/api/uploads/{id}", axum::routing::delete(delete_upload))
        .route("/api/events", get(events))
        .route("/api/tidal/ws", get(tidal_ws))
        .route("/api/tidal/install", post(tidal_install))
        .route("/api/tidal/state", get(tidal_state))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

async fn tool_version(name: &str, arg: &str) -> ToolStatus {
    let out = tokio::process::Command::new(name).arg(arg).output().await;
    match out {
        Ok(o) => {
            let text = if o.stdout.is_empty() { o.stderr } else { o.stdout };
            let first = String::from_utf8_lossy(&text).lines().next().unwrap_or("").trim().to_string();
            ToolStatus { name: name.into(), available: true, version: first }
        }
        Err(_) => ToolStatus { name: name.into(), available: false, version: String::new() },
    }
}

fn dir_writable(p: &str) -> bool {
    let p = PathBuf::from(p);
    if !p.is_dir() {
        return false;
    }
    let probe = p.join(".upbeat-write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

async fn status(State(s): State<Shared>) -> ApiResult<SystemStatus> {
    let (sox, flac, ffmpeg, py) = tokio::join!(
        tool_version("sox", "--version"),
        tool_version("flac", "--version"),
        tool_version("ffmpeg", "-version"),
        tool_version("python3", "--version"),
    );
    let tidal = match s.tidal.binary() {
        Some(p) => ToolStatus { name: "tidal-dl-ng".into(), available: true, version: p.display().to_string() },
        None => ToolStatus { name: "tidal-dl-ng".into(), available: false, version: String::new() },
    };
    let settings = s.settings();
    Ok(Json(SystemStatus {
        version: env!("CARGO_PKG_VERSION").into(),
        tools: vec![sox, flac, ffmpeg, py, tidal],
        inbox_ok: dir_writable(&settings.inbox_dir),
        output_ok: dir_writable(&settings.output_dir),
        data_dir: s.data_dir.display().to_string(),
    }))
}

async fn stats(State(s): State<Shared>) -> ApiResult<Stats> {
    let inbox = PathBuf::from(s.settings().inbox_dir);
    let releases = blocking(move || Ok(library::discover(&inbox).map(|v| v.len()).unwrap_or(0))).await?;
    let (jobs_total, failed_jobs) = s.db.job_counts()?;
    let (uploads_total, uploads_live) = s.db.upload_counts()?;
    Ok(Json(Stats { releases, active_jobs: s.jobs.active_count(), jobs_total, uploads_total, uploads_live, failed_jobs }))
}

async fn get_settings(State(s): State<Shared>) -> ApiResult<Settings> {
    Ok(Json(s.settings()))
}

async fn put_settings(State(s): State<Shared>, Json(mut new): Json<Settings>) -> ApiResult<Settings> {
    new.max_concurrent_jobs = new.max_concurrent_jobs.clamp(1, 32);
    if new.folder_template.trim().is_empty() {
        new.folder_template = DEFAULT_FOLDER_TEMPLATE.into();
    }
    s.db.save_settings(&new)?;
    s.jobs.set_concurrency(new.max_concurrent_jobs);
    *s.settings.write().unwrap() = new.clone();
    let _ = s.events.send(Event::ReleasesChanged);
    Ok(Json(new))
}

// ---------------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------------

/// Resolve a release id to (inbox-relative path, absolute folder).
fn release_dir(s: &Shared, id: &str) -> Result<(String, PathBuf), AppError> {
    let rel = folder_from_id(id)?;
    let dir = PathBuf::from(s.settings().inbox_dir).join(&rel);
    if !dir.is_dir() {
        return Err(not_found("release"));
    }
    Ok((rel, dir))
}

/// Last path component, for job titles.
fn leaf(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Resolve a file inside a release, given as a path relative to the release folder.
fn release_file(dir: &FsPath, rel: &str) -> Result<PathBuf, AppError> {
    safe_rel_path(rel)?;
    Ok(dir.join(rel))
}

async fn list_releases(State(s): State<Shared>) -> ApiResult<Vec<ReleaseSummary>> {
    let settings = s.settings();
    let lib = s.library.clone();
    let mut list = blocking(move || lib.scan(FsPath::new(&settings.inbox_dir), &settings.folder_template)).await?;
    for r in &mut list {
        r.uploaded = s.db.uploaded_for_folder(&r.folder_name).unwrap_or_default();
    }
    Ok(Json(list))
}

async fn load_detail(s: &Shared, id: &str) -> Result<ReleaseDetail, AppError> {
    let (rel, dir) = release_dir(s, id)?;
    let settings = s.settings();
    let lib = s.library.clone();
    let cache = s.spectrogram_cache();
    let mut d = blocking(move || {
        let mut d = lib.analyse(&dir, &rel, &settings.folder_template)?;
        d.spectrograms = d
            .tracks
            .iter()
            .map(|t| {
                let p = dir.join(&t.file_name);
                SpectrogramInfo {
                    file_name: t.file_name.clone(),
                    full_ready: audio::spectrogram_path(&cache, &p, SpecKind::Full, &settings.spectrogram_zoom_start, &settings.spectrogram_zoom_duration).exists(),
                    zoom_ready: audio::spectrogram_path(&cache, &p, SpecKind::Zoom, &settings.spectrogram_zoom_start, &settings.spectrogram_zoom_duration).exists(),
                }
            })
            .collect();
        Ok(d)
    })
    .await?;
    d.summary.uploaded = s.db.uploaded_for_folder(&d.summary.folder_name).unwrap_or_default();
    Ok(d)
}

async fn release_detail(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<ReleaseDetail> {
    Ok(Json(load_detail(&s, &id).await?))
}

fn image_response(bytes: Vec<u8>, mime: &str) -> Response {
    ([(header::CONTENT_TYPE, mime.to_string()), (header::CACHE_CONTROL, "no-cache".to_string())], bytes).into_response()
}

async fn cover(State(s): State<Shared>, Path(id): Path<String>) -> Result<Response, AppError> {
    let (_, dir) = release_dir(&s, &id)?;
    if let Some(p) = library::cover_path(&dir) {
        let mime = mime_guess::from_path(&p).first_or_octet_stream().to_string();
        return Ok(image_response(tokio::fs::read(&p).await?, &mime));
    }
    let pic = blocking(move || {
        for f in library::audio_files(&dir)? {
            if let Some(p) = tags::embedded_picture(&f)? {
                return Ok(Some(p));
            }
        }
        Ok(None)
    })
    .await?;
    match pic {
        Some((bytes, mime)) => Ok(image_response(bytes, &mime)),
        None => Err(not_found("cover")),
    }
}

async fn upload_cover(State(s): State<Shared>, Path(id): Path<String>, mut mp: Multipart) -> ApiResult<serde_json::Value> {
    let (folder, dir) = release_dir(&s, &id)?;
    while let Some(field) = mp.next_field().await? {
        let name = field.file_name().unwrap_or("cover.jpg").to_lowercase();
        let bytes = field.bytes().await?;
        let ext = if name.ends_with(".png") { "png" } else { "jpg" };
        for old in ["cover.jpg", "cover.jpeg", "cover.png"] {
            let _ = tokio::fs::remove_file(dir.join(old)).await;
        }
        tokio::fs::write(dir.join(format!("cover.{ext}")), &bytes).await?;
        s.library.invalidate(&folder);
        let _ = s.events.send(Event::ReleasesChanged);
        return Ok(Json(serde_json::json!({"ok": true})));
    }
    Err(AppError(StatusCode::BAD_REQUEST, "no file uploaded".into()))
}

async fn extract_cover(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<serde_json::Value> {
    let (_, dir) = release_dir(&s, &id)?;
    let written = blocking(move || {
        for f in library::audio_files(&dir)? {
            if let Some((bytes, mime)) = tags::embedded_picture(&f)? {
                let name = if mime.contains("png") { "cover.png" } else { "cover.jpg" };
                std::fs::write(dir.join(name), bytes)?;
                return Ok(name.to_string());
            }
        }
        anyhow::bail!("no embedded artwork found in any track")
    })
    .await?;
    let _ = s.events.send(Event::ReleasesChanged);
    Ok(Json(serde_json::json!({ "file": written })))
}

static ON_DEMAND: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(audio::parallelism()));

#[derive(Deserialize)]
struct SpecQuery {
    file: String,
}

async fn spectrogram(State(s): State<Shared>, Path((id, kind)): Path<(String, String)>, Query(q): Query<SpecQuery>) -> Result<Response, AppError> {
    let (_, dir) = release_dir(&s, &id)?;
    let audio_path = release_file(&dir, &q.file)?;
    let kind = SpecKind::parse(&kind).ok_or_else(|| not_found("spectrogram kind"))?;
    if !audio_path.is_file() || !tags::is_audio(&audio_path) {
        return Err(not_found("track"));
    }
    let settings = s.settings();
    let out = audio::spectrogram_path(&s.spectrogram_cache(), &audio_path, kind, &settings.spectrogram_zoom_start, &settings.spectrogram_zoom_duration);
    if !out.exists() {
        // Generate on demand, bounded so a page full of images can't fork-bomb sox.
        let _permit = ON_DEMAND.acquire().await.map_err(anyhow::Error::from)?;
        if !out.exists() {
            let ap = audio_path.clone();
            let dur = blocking(move || Ok(tags::read_track(&ap).map(|t| t.duration_secs).unwrap_or(0.0))).await?;
            audio::generate_spectrogram(None, &audio_path, &out, kind, &settings.spectrogram_zoom_start, &settings.spectrogram_zoom_duration, dur).await?;
        }
    }
    let bytes = tokio::fs::read(&out).await?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=3600")], bytes).into_response())
}

#[derive(Deserialize, Default)]
struct ForceBody {
    #[serde(default)]
    force: bool,
}

async fn spectrogram_job(State(s): State<Shared>, Path(id): Path<String>, body: Option<Json<ForceBody>>) -> ApiResult<Job> {
    let (folder, dir) = release_dir(&s, &id)?;
    let st = s.settings();
    let cache = s.spectrogram_cache();
    let force = body.map(|b| b.force).unwrap_or(false);
    Ok(Json(s.jobs.spawn(JobKind::Spectrograms, format!("Spectrograms · {}", leaf(&folder)), Some(id), move |ctx| {
        audio::spectrogram_job(ctx, dir, cache, st.spectrogram_zoom_start, st.spectrogram_zoom_duration, force)
    })?))
}

async fn verify_job(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Job> {
    let (folder, dir) = release_dir(&s, &id)?;
    let lib = s.library.clone();
    let f2 = folder.clone();
    Ok(Json(s.jobs.spawn(JobKind::Verify, format!("Verify · {}", leaf(&folder)), Some(id), move |ctx| async move {
        audio::verify_flacs(&ctx, &dir, 0.0, 1.0).await?;
        lib.invalidate(&f2);
        Ok(())
    })?))
}

#[derive(Deserialize)]
struct TranscodeBody {
    versions: Vec<Version>,
}

async fn transcode_job(State(s): State<Shared>, Path(id): Path<String>, Json(b): Json<TranscodeBody>) -> ApiResult<Job> {
    let (folder, _) = release_dir(&s, &id)?;
    let st = s.clone();
    let labels: Vec<_> = b.versions.iter().map(|v| v.label()).collect();
    Ok(Json(s.jobs.spawn(JobKind::Transcode, format!("Transcode {} · {}", labels.join(", "), leaf(&folder)), Some(id), move |ctx| {
        pipeline::run_transcode(ctx, st, folder, b.versions)
    })?))
}

#[derive(Deserialize)]
struct TorrentBody {
    tracker: Tracker,
}

async fn torrent_job(State(s): State<Shared>, Path(id): Path<String>, Json(b): Json<TorrentBody>) -> ApiResult<Job> {
    let (folder, _) = release_dir(&s, &id)?;
    let st = s.clone();
    Ok(Json(s.jobs.spawn(JobKind::Torrent, format!("Torrent ({}) · {}", b.tracker.label(), leaf(&folder)), Some(id), move |ctx| {
        pipeline::run_torrent(ctx, st, folder, b.tracker)
    })?))
}

async fn edit_tags(State(s): State<Shared>, Path(id): Path<String>, Json(req): Json<TagEditRequest>) -> ApiResult<ReleaseDetail> {
    let (folder, dir) = release_dir(&s, &id)?;
    let picked: Vec<PathBuf> = req.files.iter().map(|f| release_file(&dir, f)).collect::<Result<_, _>>()?;
    blocking(move || {
        let targets: Vec<PathBuf> = if picked.is_empty() { library::audio_files(&dir)? } else { picked };
        for t in targets {
            if !t.is_file() || !tags::is_audio(&t) {
                anyhow::bail!("{} is not an audio file in this release", library::rel_path(&dir, &t));
            }
            tags::write_track(&t, &req.ops)?;
        }
        Ok(())
    })
    .await?;
    s.library.invalidate(&folder);
    let _ = s.events.send(Event::ReleasesChanged);
    Ok(Json(load_detail(&s, &id).await?))
}

async fn rename_files(State(s): State<Shared>, Path(id): Path<String>, Json(req): Json<RenameFilesRequest>) -> ApiResult<Vec<RenamePreview>> {
    let detail = load_detail(&s, &id).await?;
    let (folder, dir) = release_dir(&s, &id)?;
    let discs = {
        let mut d: Vec<u32> = detail.tracks.iter().map(|t| t.disc.unwrap_or(1)).collect();
        d.sort();
        d.dedup();
        d.len()
    };
    let previews: Vec<RenamePreview> = detail
        .tracks
        .iter()
        .map(|t| {
            let name = library::render_track_name(&req.pattern, t, &detail.info, discs);
            // keep the file in its own subfolder (CD1/, CD2/ …)
            let to = match t.file_name.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{name}"),
                None => name,
            };
            RenamePreview { from: t.file_name.clone(), to }
        })
        .collect();
    for p in &previews {
        safe_rel_path(&p.from)?;
        safe_rel_path(&p.to)?;
    }
    let mut targets: Vec<&str> = previews.iter().map(|p| p.to.as_str()).collect();
    targets.sort();
    targets.dedup();
    if targets.len() != previews.len() {
        return Err(AppError(StatusCode::BAD_REQUEST, "the pattern produces duplicate file names".into()));
    }
    if req.apply {
        let pv = previews.clone();
        blocking(move || {
            // two-phase rename to avoid collisions between old and new names
            let mut staged = Vec::new();
            for (i, p) in pv.iter().enumerate() {
                if p.from != p.to {
                    let tmp = dir.join(format!(".rename-{i}.tmp"));
                    std::fs::rename(dir.join(&p.from), &tmp)?;
                    staged.push((tmp, dir.join(&p.to)));
                }
            }
            for (tmp, to) in staged {
                if to.exists() {
                    anyhow::bail!("{} already exists", to.display());
                }
                std::fs::rename(tmp, to)?;
            }
            Ok(())
        })
        .await?;
        s.library.invalidate(&folder);
        let _ = s.events.send(Event::ReleasesChanged);
    }
    Ok(Json(previews))
}

async fn rename_folder(State(s): State<Shared>, Path(id): Path<String>, Json(req): Json<RenameFolderRequest>) -> ApiResult<serde_json::Value> {
    let (folder, dir) = release_dir(&s, &id)?;
    let name = library::sanitize_file_name(&req.name);
    let new_dir = blocking(move || library::rename_release(&dir, &name)).await?;
    s.library.invalidate(&folder);
    let _ = s.events.send(Event::ReleasesChanged);
    // the folder keeps its parent (e.g. tidal-dl-ng's Albums/), only the last component changes
    let new_rel = library::rel_path(FsPath::new(&s.settings().inbox_dir), &new_dir);
    let new_name = new_dir.file_name().unwrap().to_string_lossy().to_string();
    Ok(Json(serde_json::json!({ "id": release_id(&new_rel), "folder": new_name })))
}

#[derive(Deserialize)]
struct DeleteFileBody {
    name: String,
}

async fn delete_file(State(s): State<Shared>, Path(id): Path<String>, Json(b): Json<DeleteFileBody>) -> ApiResult<serde_json::Value> {
    let (folder, dir) = release_dir(&s, &id)?;
    let p = release_file(&dir, &b.name)?;
    if !p.exists() {
        return Err(not_found("file"));
    }
    if p.is_dir() {
        tokio::fs::remove_dir_all(&p).await?;
    } else {
        tokio::fs::remove_file(&p).await?;
    }
    s.library.invalidate(&folder);
    let _ = s.events.send(Event::ReleasesChanged);
    Ok(Json(serde_json::json!({"ok": true})))
}

async fn upload(State(s): State<Shared>, Path(id): Path<String>, Json(req): Json<UploadRequest>) -> ApiResult<Job> {
    let (folder, _) = release_dir(&s, &id)?;
    let st = s.clone();
    let title = format!(
        "{} → {}{}",
        leaf(&folder),
        req.tracker.label(),
        if req.dry_run { " (dry run)" } else { "" }
    );
    Ok(Json(s.jobs.spawn(JobKind::Upload, title, Some(id), move |ctx| pipeline::run_upload(ctx, st, folder, req))?))
}

// ---------------------------------------------------------------------------
// Jobs & history
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

async fn list_jobs(State(s): State<Shared>, Query(q): Query<LimitQuery>) -> ApiResult<Vec<Job>> {
    Ok(Json(s.db.list_jobs(q.limit.unwrap_or(200).clamp(1, 2000))?))
}

async fn clear_jobs(State(s): State<Shared>) -> ApiResult<serde_json::Value> {
    let n = s.db.clear_finished_jobs()?;
    Ok(Json(serde_json::json!({ "deleted": n })))
}

async fn job_detail(State(s): State<Shared>, Path(id): Path<i64>) -> ApiResult<JobDetail> {
    let job = s.db.get_job(id)?.ok_or_else(|| not_found("job"))?;
    Ok(Json(JobDetail { job, logs: s.db.job_logs(id)? }))
}

async fn cancel_job(State(s): State<Shared>, Path(id): Path<i64>) -> ApiResult<serde_json::Value> {
    Ok(Json(serde_json::json!({ "cancelled": s.jobs.cancel(id) })))
}

async fn list_uploads(State(s): State<Shared>, Query(q): Query<LimitQuery>) -> ApiResult<Vec<UploadRecord>> {
    Ok(Json(s.db.list_uploads(q.limit.unwrap_or(500).clamp(1, 5000))?))
}

async fn delete_upload(State(s): State<Shared>, Path(id): Path<i64>) -> ApiResult<serde_json::Value> {
    s.db.delete_upload(id)?;
    Ok(Json(serde_json::json!({"ok": true})))
}

async fn events(State(s): State<Shared>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let stream = BroadcastStream::new(s.events.subscribe()).filter_map(|r| async move {
        match r {
            Ok(ev) => Some(Ok(SseEvent::default().data(serde_json::to_string(&ev).unwrap_or_default()))),
            // Lagged: tell the client to refetch everything.
            Err(_) => Some(Ok(SseEvent::default().data(serde_json::to_string(&Event::ReleasesChanged).unwrap()))),
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

// ---------------------------------------------------------------------------
// tidal-dl-ng
// ---------------------------------------------------------------------------

async fn tidal_state(State(s): State<Shared>) -> ApiResult<TermOut> {
    Ok(Json(s.tidal.state()))
}

#[derive(Deserialize)]
struct InstallBody {
    spec: Option<String>,
}

async fn tidal_install(State(s): State<Shared>, Json(b): Json<InstallBody>) -> ApiResult<Job> {
    let spec = b.spec.filter(|x| !x.trim().is_empty()).unwrap_or_else(|| s.settings().tidal_pip_spec);
    Ok(Json(s.tidal.install(spec)?))
}

async fn tidal_ws(State(s): State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| tidal_socket(s, socket))
}

async fn tidal_socket(s: Shared, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let send = |m: &TermOut| Message::Text(serde_json::to_string(m).unwrap_or_default().into());
    let mut sub = s.tidal.tx.subscribe();
    let _ = tx.send(send(&s.tidal.state())).await;
    let sb = s.tidal.scrollback();
    if !sb.is_empty() {
        let _ = tx.send(send(&TermOut::Output { data: sb })).await;
    }
    loop {
        tokio::select! {
            msg = rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(text) = msg else { continue };
                let Ok(cmd) = serde_json::from_str::<TermIn>(&text) else { continue };
                let res = match cmd {
                    TermIn::Run { args } => {
                        let cwd = PathBuf::from(s.settings().tidal_download_dir);
                        s.tidal.run(&args, &cwd)
                    }
                    TermIn::Input { data } => s.tidal.input(&data),
                    TermIn::Kill => { s.tidal.kill(); Ok(()) }
                    TermIn::Clear => { s.tidal.clear(); Ok(()) }
                };
                if let Err(e) = res {
                    let _ = tx.send(send(&TermOut::Output { data: format!("\x1b[31m{e:#}\x1b[0m\r\n") })).await;
                }
                let _ = tx.send(send(&s.tidal.state())).await;
            }
            out = sub.recv() => {
                match out {
                    Ok(m) => {
                        let exit = matches!(m, TermOut::Exit { .. });
                        if tx.send(send(&m)).await.is_err() { break; }
                        if exit { let _ = tx.send(send(&s.tidal.state())).await; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }
}
