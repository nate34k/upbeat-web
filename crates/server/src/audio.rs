//! Audio processing: spectrograms (sox), FLAC verification (flac) and
//! transcoding (sox / ffmpeg). All work runs in parallel per track.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use common::Version;
use futures::stream::{self, StreamExt};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::jobs::JobCtx;
use crate::library::{self, audio_files};
use crate::tags;

pub fn parallelism() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8)
}

// ---------------------------------------------------------------------------
// Spectrograms
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SpecKind {
    Full,
    Zoom,
}

impl SpecKind {
    pub fn parse(s: &str) -> Option<SpecKind> {
        match s {
            "full" => Some(SpecKind::Full),
            "zoom" => Some(SpecKind::Zoom),
            _ => None,
        }
    }
    fn file(&self) -> &'static str {
        match self {
            SpecKind::Full => "full.png",
            SpecKind::Zoom => "zoom.png",
        }
    }
}

/// Cache location for a track's spectrograms; keyed on content identity so it
/// survives folder renames only when the file is unchanged.
pub fn spectrogram_path(cache_root: &Path, audio: &Path, kind: SpecKind, zoom_start: &str, zoom_dur: &str) -> PathBuf {
    let meta = std::fs::metadata(audio).ok();
    let mut h = Sha256::new();
    // full path: CD1/01.flac and CD2/01.flac must not share a cache entry
    h.update(audio.to_string_lossy().as_bytes());
    if let Some(m) = &meta {
        h.update(m.len().to_le_bytes());
        if let Ok(t) = m.modified() {
            h.update(format!("{t:?}").as_bytes());
        }
    }
    if kind == SpecKind::Zoom {
        h.update(zoom_start.as_bytes());
        h.update(zoom_dur.as_bytes());
    }
    let key = hex::encode(&h.finalize()[..12]);
    cache_root.join(key).join(kind.file())
}

fn parse_ts(s: &str) -> f64 {
    let mut total = 0.0;
    for part in s.split(':') {
        total = total * 60.0 + part.trim().parse::<f64>().unwrap_or(0.0);
    }
    total
}

pub async fn generate_spectrogram(
    ctx: Option<&JobCtx>,
    audio: &Path,
    out: &Path,
    kind: SpecKind,
    zoom_start: &str,
    zoom_dur: &str,
    duration: f64,
) -> Result<()> {
    if let Some(parent) = out.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let title = audio.file_name().unwrap_or_default().to_string_lossy().to_string();
    let tmp = out.with_extension("tmp.png");
    let mut cmd = Command::new("sox");
    cmd.arg(audio).arg("-n").arg("remix").arg("1").arg("spectrogram");
    match kind {
        SpecKind::Full => {
            cmd.args(["-x", "3000", "-y", "513", "-z", "120", "-w", "Kaiser"]);
            cmd.arg("-t").arg(format!("{title} (full)"));
        }
        SpecKind::Zoom => {
            let mut start = parse_ts(zoom_start);
            let dur = parse_ts(zoom_dur).max(0.5);
            if start + dur > duration {
                start = (duration / 2.0 - dur / 2.0).max(0.0);
            }
            cmd.args(["-X", "500", "-y", "1025", "-z", "120", "-w", "Kaiser"]);
            cmd.arg("-S").arg(format!("{start:.2}")).arg("-d").arg(format!("{dur:.2}"));
            cmd.arg("-t").arg(format!("{title} (zoom {start:.0}s +{dur:.1}s)"));
        }
    }
    cmd.arg("-c").arg("upbeat-web").arg("-o").arg(&tmp);
    let (ok, _, err) = match ctx {
        Some(c) => c.run(&mut cmd, true).await?,
        None => {
            let o = cmd.output().await?;
            (o.status.success(), String::new(), String::from_utf8_lossy(&o.stderr).to_string())
        }
    };
    if !ok {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!("sox failed for {title}: {}", err.trim());
    }
    tokio::fs::rename(&tmp, out).await?;
    Ok(())
}

pub async fn spectrogram_job(ctx: JobCtx, dir: PathBuf, cache: PathBuf, zoom_start: String, zoom_dur: String, force: bool) -> Result<()> {
    let files = audio_files(&dir)?;
    if files.is_empty() {
        bail!("no audio files found");
    }
    let total = files.len() * 2;
    let done = Arc::new(AtomicUsize::new(0));
    ctx.info(format!("Generating spectrograms for {} tracks", files.len()));
    let work: Vec<(PathBuf, SpecKind)> =
        files.iter().flat_map(|f| [(f.clone(), SpecKind::Full), (f.clone(), SpecKind::Zoom)]).collect();
    let results: Vec<Result<()>> = stream::iter(work)
        .map(|(f, kind)| {
            let ctx = ctx.clone();
            let cache = cache.clone();
            let (zs, zd) = (zoom_start.clone(), zoom_dur.clone());
            let done = done.clone();
            async move {
                ctx.check_cancelled()?;
                let out = spectrogram_path(&cache, &f, kind, &zs, &zd);
                if force || !out.exists() {
                    let dur = tokio::task::spawn_blocking({
                        let f = f.clone();
                        move || tags::read_track(&f).map(|t| t.duration_secs).unwrap_or(0.0)
                    })
                    .await
                    .unwrap_or(0.0);
                    generate_spectrogram(Some(&ctx), &f, &out, kind, &zs, &zd, dur).await?;
                }
                let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                ctx.progress(n as f32 / total as f32, format!("Spectrograms {n}/{total}"));
                Ok(())
            }
        })
        .buffer_unordered(parallelism())
        .collect()
        .await;
    for r in results {
        r?;
    }
    ctx.info("Spectrograms ready — review them before uploading");
    Ok(())
}

// ---------------------------------------------------------------------------
// FLAC verification (flac -t, fix missing MD5 with flac -f8)
// ---------------------------------------------------------------------------

pub async fn verify_flacs(ctx: &JobCtx, dir: &Path, base: f32, span: f32) -> Result<()> {
    let files: Vec<PathBuf> = audio_files(dir)?.into_iter().filter(|p| tags::is_flac(p)).collect();
    let total = files.len().max(1);
    let done = Arc::new(AtomicUsize::new(0));
    let root = dir.to_path_buf();
    let results: Vec<Result<()>> = stream::iter(files)
        .map(|f| {
            let ctx = ctx.clone();
            let done = done.clone();
            let root = root.clone();
            async move {
                ctx.check_cancelled()?;
                let name = library::rel_path(&root, &f);
                let (ok, _, err) = ctx.run(Command::new("flac").arg("-t").arg("-s").arg(&f), true).await?;
                if !ok {
                    bail!("{name} failed verification: {}", err.trim());
                }
                if err.contains("cannot check MD5 signature since it was unset") {
                    ctx.warn(format!("{name}: MD5 signature unset — re-encoding to set it"));
                    let (ok, _, err) = ctx.run(Command::new("flac").arg("-f8").arg("-s").arg(&f), true).await?;
                    if !ok {
                        bail!("failed to set MD5 for {name}: {}", err.trim());
                    }
                    let (ok, _, err) = ctx.run(Command::new("flac").arg("-t").arg("-s").arg(&f), true).await?;
                    if !ok {
                        bail!("{name} failed re-verification: {}", err.trim());
                    }
                }
                ctx.info(format!("✓ {name}"));
                let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                ctx.progress(base + span * n as f32 / total as f32, format!("Verifying FLAC {n}/{total}"));
                Ok(())
            }
        })
        .buffer_unordered(parallelism())
        .collect()
        .await;
    for r in results {
        r?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Transcoding
// ---------------------------------------------------------------------------

/// Work out the folder name for a transcode of `src_dir`.
pub fn transcode_folder_name(src_folder: &str, src_version: Version, target: Version, src_rate: u32) -> String {
    let rate = library::target_rate(src_rate);
    let src_khz = format!("{}kHz", library::khz_label(src_rate));
    let dst_khz = format!("{}kHz", library::khz_label(rate));
    let renamed = src_folder.replace(src_version.label(), target.label()).replace(&src_khz, &dst_khz);
    if renamed == src_folder {
        format!("{src_folder} [{}]", target.label())
    } else {
        renamed
    }
}

pub async fn transcode(
    ctx: &JobCtx,
    src_dir: &Path,
    target: Version,
    src_version: Version,
    src_rate: u32,
    base: f32,
    span: f32,
) -> Result<PathBuf> {
    if target == src_version {
        return Ok(src_dir.to_path_buf());
    }
    if target == Version::Flac24 {
        bail!("cannot create a 24-bit version from a 16-bit source");
    }
    let folder = src_dir.file_name().unwrap().to_string_lossy().to_string();
    let out_dir = src_dir
        .parent()
        .ok_or_else(|| anyhow!("no parent"))?
        .join(transcode_folder_name(&folder, src_version, target, src_rate));
    if out_dir.exists() {
        ctx.warn(format!("{} folder already exists, reusing: {}", target.label(), out_dir.display()));
        return Ok(out_dir);
    }
    let tmp_dir = out_dir.with_file_name(format!(".partial-{}", out_dir.file_name().unwrap().to_string_lossy()));
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    tokio::fs::create_dir_all(&tmp_dir).await?;
    ctx.info(format!("Transcoding to {} → {}", target.label(), out_dir.file_name().unwrap().to_string_lossy()));

    let rate = library::target_rate(src_rate);
    // Walk the whole release so disc folders (CD1/, CD2/) keep their layout.
    let entries = {
        let d = src_dir.to_path_buf();
        tokio::task::spawn_blocking(move || library::release_entries(&d)).await??
    };
    for e in entries.iter().filter(|e| e.is_dir) {
        tokio::fs::create_dir_all(tmp_dir.join(&e.rel)).await?;
    }
    let flacs: Vec<PathBuf> = entries.iter().filter(|e| !e.is_dir && tags::is_flac(&e.path)).map(|e| e.path.clone()).collect();
    for e in entries.iter().filter(|e| !e.is_dir && !library::is_music_like(&e.path)) {
        tokio::fs::copy(&e.path, tmp_dir.join(&e.rel)).await?;
    }
    let src_root = src_dir.to_path_buf();
    let total = flacs.len().max(1);
    let done = Arc::new(AtomicUsize::new(0));
    let results: Vec<Result<()>> = stream::iter(flacs)
        .map(|f| {
            let ctx = ctx.clone();
            let tmp_dir = tmp_dir.clone();
            let done = done.clone();
            let src_root = src_root.clone();
            async move {
                ctx.check_cancelled()?;
                let name = library::rel_path(&src_root, &f);
                let out = match target {
                    Version::Flac16 => tmp_dir.join(&name),
                    _ => tmp_dir.join(&name).with_extension("mp3"),
                };
                let mut attempt = 0;
                loop {
                    attempt += 1;
                    let mut cmd;
                    match target {
                        Version::Flac16 => {
                            cmd = Command::new("sox");
                            cmd.arg(&f).arg("-G").arg("-b").arg("16").arg(&out).arg("rate").arg("-v").arg("-L").arg(rate.to_string()).arg("dither");
                        }
                        _ => {
                            cmd = Command::new("ffmpeg");
                            cmd.args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&f).args(["-map", "0:a", "-codec:a", "libmp3lame"]);
                            if target == Version::Mp3320 {
                                cmd.args(["-b:a", "320k"]);
                            } else {
                                cmd.args(["-q:a", "0"]);
                            }
                            if src_rate > 48_000 {
                                cmd.arg("-ar").arg(rate.to_string());
                            }
                            cmd.args(["-map_metadata", "0", "-id3v2_version", "3", "-y"]).arg(&out);
                        }
                    }
                    let (ok, _, err) = ctx.run(&mut cmd, true).await?;
                    if ok {
                        break;
                    }
                    if attempt >= 3 {
                        bail!("failed to transcode {name} after 3 attempts: {}", err.trim());
                    }
                    ctx.warn(format!("Attempt {attempt} failed for {name}, retrying…"));
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
                if target == Version::Flac16 {
                    // sox does not always carry every tag over; copy them explicitly.
                    let (src, dst) = (f.clone(), out.clone());
                    if let Err(e) = tokio::task::spawn_blocking(move || tags::copy_tags(&src, &dst)).await? {
                        ctx.warn(format!("could not copy tags to {name}: {e:#}"));
                    }
                }
                let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                ctx.progress(base + span * n as f32 / total as f32, format!("{} {n}/{total}", target.label()));
                Ok(())
            }
        })
        .buffer_unordered(parallelism())
        .collect()
        .await;
    if let Some(e) = results.into_iter().find_map(|r| r.err()) {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(e);
    }
    tokio::fs::rename(&tmp_dir, &out_dir).await?;
    ctx.info(format!("{} ready: {}", target.label(), out_dir.display()));
    Ok(out_dir)
}

/// Recursively copy a directory (upbeat always copies rather than moves).
pub fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let t = dst.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t)?;
        } else {
            std::fs::copy(&p, &t)?;
        }
    }
    Ok(())
}
