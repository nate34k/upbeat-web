//! The ONLY module that talks to the outside world. It is used exclusively by
//! the upload pipeline: image hosts (PTPImg, ImgBB), the optional hi-res cover
//! lookup, and the OPS / RED upload APIs. Nothing else in upbeat-web makes
//! network requests.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use common::{Tracker, UploadMetadata, Version};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("upbeat-web/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(120))
        .build()?)
}

// ---------------------------------------------------------------------------
// Image hosts
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PtpimgResponse {
    code: String,
    ext: String,
}

pub async fn ptpimg_upload_file(api_key: &str, path: &Path) -> Result<String> {
    let bytes = tokio::fs::read(path).await?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let form = Form::new()
        .text("api_key", api_key.to_string())
        .part("file-upload[]", Part::bytes(bytes).file_name(name).mime_str(mime.as_ref())?);
    ptpimg_post(form).await
}

pub async fn ptpimg_upload_url(api_key: &str, url: &str) -> Result<String> {
    let form = Form::new().text("api_key", api_key.to_string()).text("link-upload", url.to_string());
    ptpimg_post(form).await
}

async fn ptpimg_post(form: Form) -> Result<String> {
    let resp = client()?
        .post("https://ptpimg.me/upload.php")
        .header("referer", "https://ptpimg.me/index.php")
        .multipart(form)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    let parsed: Vec<PtpimgResponse> =
        serde_json::from_str(&text).with_context(|| format!("unexpected PTPImg response ({status}): {text}"))?;
    let r = parsed.first().ok_or_else(|| anyhow!("PTPImg returned no image"))?;
    Ok(format!("https://ptpimg.me/{}.{}", r.code, r.ext))
}

pub async fn imgbb_upload(api_key: &str, image: Vec<u8>, file_name: &str) -> Result<String> {
    let mime = mime_guess::from_path(file_name).first_or(mime_guess::mime::IMAGE_JPEG);
    let form = Form::new().part("image", Part::bytes(image).file_name(file_name.to_string()).mime_str(mime.as_ref())?);
    let json: serde_json::Value = client()?
        .post(format!("https://api.imgbb.com/1/upload?key={api_key}"))
        .multipart(form)
        .send()
        .await?
        .json()
        .await?;
    if json.get("success").and_then(|s| s.as_bool()) == Some(true) {
        json["data"]["url"].as_str().map(|s| s.to_string()).ok_or_else(|| anyhow!("unexpected ImgBB response"))
    } else {
        bail!("ImgBB upload failed: {}", json["error"]["message"].as_str().or(json["data"]["error"].as_str()).unwrap_or("unknown error"))
    }
}

pub async fn download(url: &str) -> Result<Vec<u8>> {
    let resp = client()?.get(url).send().await?.error_for_status()?;
    Ok(resp.bytes().await?.to_vec())
}

/// Look up the hi-res Apple Music artwork for a barcode via Harmony
/// (same approach as upbeat's `fetch_hires_cover_art_url`).
pub async fn hires_cover_url(barcode: &str) -> Result<String> {
    let url = format!("https://harmony.pulsewidth.org.uk/release?gtin={barcode}&deezer=&itunes=&spotify=&tidal=");
    let html = client()?.get(url).send().await?.text().await?;
    let doc = scraper::Html::parse_document(&html);
    let sel = scraper::Selector::parse(".cover-image a").map_err(|e| anyhow!("{e:?}"))?;
    doc.select(&sel)
        .next()
        .and_then(|e| e.value().attr("href"))
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("no hi-res cover found for barcode {barcode}"))
}

// ---------------------------------------------------------------------------
// Tracker uploads
// ---------------------------------------------------------------------------

pub struct TrackerConfig {
    pub tracker: Tracker,
    pub base_url: String,
    pub api_key: String,
}

/// Build the form fields exactly as upbeat did (minus the binary torrent part).
pub fn build_form(tracker: Tracker, meta: &UploadMetadata, version: Version, cover_url: Option<&str>, torrent_name: &str) -> Vec<(String, String)> {
    let mut f: Vec<(String, String)> = Vec::new();
    let mut push = |k: &str, v: String| f.push((k.to_string(), v));
    push("file_input", format!("(binary data: {torrent_name})"));
    push("type", "0".into());
    push(
        "releasetype",
        match tracker {
            Tracker::Red => meta.release_type.red_code(),
            _ => meta.release_type.ops_code(),
        }
        .into(),
    );
    push("title", meta.title.clone());
    push("year", meta.year.to_string());
    push("media", meta.media.clone());
    push("format", version.format().into());
    push("bitrate", version.bitrate().into());
    push("image", cover_url.unwrap_or("").to_string());
    push("album_desc", meta.description.clone());
    push("tags", meta.tags.clone());
    if tracker == Tracker::Ops {
        push("remaster", "1".into());
    }
    push("remaster_year", meta.year.to_string());
    let label = meta.label.trim();
    if !label.is_empty() && !label.eq_ignore_ascii_case("[no label]") {
        push("record_label", label.to_string());
        push("remaster_record_label", label.to_string());
    }
    if !meta.catalog_number.trim().is_empty() {
        push("remaster_catalogue_number", meta.catalog_number.trim().to_string());
    }
    for a in &meta.artists {
        if !a.trim().is_empty() {
            push("artists[]", a.trim().to_string());
            push("importance[]", "1".into());
        }
    }
    f
}

pub struct UploadResult {
    pub url: String,
}

pub async fn upload_torrent(cfg: &TrackerConfig, torrent: &Path, form_fields: &[(String, String)]) -> Result<UploadResult> {
    if cfg.api_key.trim().is_empty() {
        bail!("{} API key is not configured", cfg.tracker.label());
    }
    let bytes = tokio::fs::read(torrent).await?;
    let name = torrent.file_name().unwrap().to_string_lossy().to_string();
    let mut form = Form::new();
    for (k, v) in form_fields {
        if k == "file_input" {
            form = form.part("file_input", Part::bytes(bytes.clone()).file_name(name.clone()).mime_str("application/x-bittorrent")?);
        } else {
            form = form.text(k.clone(), v.clone());
        }
    }
    let base = cfg.base_url.trim_end_matches('/');
    let auth = match cfg.tracker {
        Tracker::Ops => format!("token {}", cfg.api_key),
        _ => cfg.api_key.clone(),
    };
    let resp = client()?
        .post(format!("{base}/ajax.php?action=upload"))
        .header("Authorization", auth)
        .multipart(form)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    let json: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("unexpected response ({status}): {text}"))?;
    if !status.is_success() || json["status"].as_str() == Some("failure") {
        bail!("upload rejected ({status}): {}", json.get("error").map(|e| e.to_string()).unwrap_or(text));
    }
    let r = &json["response"];
    let num = |a: &str, b: &str| r[a].as_i64().or(r[b].as_i64()).unwrap_or(0);
    let (group, tid) = (num("groupId", "groupid"), num("torrentId", "torrentid"));
    Ok(UploadResult { url: format!("{base}/torrents.php?id={group}&torrentid={tid}#{tid}") })
}
