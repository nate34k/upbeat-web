//! Release discovery and analysis. Everything is derived from local files —
//! the BBCode description is built from embedded tags and audio durations
//! instead of querying MusicBrainz.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use anyhow::{anyhow, bail, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use common::{
    FileEntry, Issue, Level, ReleaseDetail, ReleaseInfo, ReleaseSummary, ReleaseType, TrackInfo, Version,
};

use crate::genre;
use crate::tags::{self, first_value, is_audio, is_flac};

pub const ILLEGAL_CHARS: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
pub const MAX_PATH_LEN: usize = 180;

pub fn release_id(folder_name: &str) -> String {
    URL_SAFE_NO_PAD.encode(folder_name.as_bytes())
}

pub fn folder_from_id(id: &str) -> Result<String> {
    let bytes = URL_SAFE_NO_PAD.decode(id).map_err(|_| anyhow!("invalid release id"))?;
    let name = String::from_utf8(bytes).map_err(|_| anyhow!("invalid release id"))?;
    safe_name(&name)?;
    Ok(name)
}

/// Reject anything that could escape the directory it is joined onto.
pub fn safe_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.contains('\0') {
        bail!("invalid name {name:?}");
    }
    Ok(())
}

pub fn sanitize_file_name(name: &str) -> String {
    let mut s: String = name.chars().filter(|c| !ILLEGAL_CHARS.contains(c) && !c.is_control()).collect();
    s = s.trim().trim_end_matches('.').to_string();
    s
}

pub fn khz_label(sample_rate: u32) -> String {
    let khz = sample_rate as f64 / 1000.0;
    if (khz - khz.round()).abs() < 0.05 {
        format!("{:.0}", khz)
    } else {
        format!("{:.1}", khz)
    }
}

pub fn source_version(bit_depth: u8) -> Version {
    if bit_depth > 16 {
        Version::Flac24
    } else {
        Version::Flac16
    }
}

/// Target sample rate for 16-bit / MP3 versions: stay in the same family (44.1 or 48 kHz).
pub fn target_rate(sample_rate: u32) -> u32 {
    if sample_rate <= 48_000 {
        sample_rate
    } else if sample_rate % 44_100 == 0 {
        44_100
    } else {
        48_000
    }
}

/// Render the folder name template.
pub fn folder_name(template: &str, info: &ReleaseInfo, version: Version, sample_rate: u32) -> String {
    let mut album = info.album.clone();
    if album.chars().count() > 65 {
        album = album.chars().take(65).collect::<String>().trim_end().to_string();
    }
    let rendered = template
        .replace("{{", "\u{1}")
        .replace("}}", "\u{2}")
        .replace("{artist}", &info.artists.join(", "))
        .replace("{album}", &album)
        .replace("{year}", &info.year.map(|y| y.to_string()).unwrap_or_default())
        .replace("{version}", version.label())
        .replace("{format}", version.format())
        .replace("{sample_rate}", &khz_label(sample_rate))
        .replace("{media}", &info.media)
        .replace("{label}", info.label.as_deref().unwrap_or(""))
        .replace("{catno}", info.catalog_number.as_deref().unwrap_or(""))
        .replace('\u{1}', "{")
        .replace('\u{2}', "}");
    sanitize_file_name(&rendered)
}

#[derive(Clone)]
struct CacheEntry {
    signature: String,
    detail: ReleaseDetail,
}

/// Caches analysed releases keyed by folder; invalidated by file size/mtime changes.
#[derive(Clone, Default)]
pub struct Library {
    cache: Arc<Mutex<HashMap<String, CacheEntry>>>,
}

fn signature(dir: &Path) -> Result<(String, i64)> {
    let mut parts = Vec::new();
    let mut newest = 0i64;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let m = e.metadata()?;
        let mt = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        newest = newest.max(mt);
        parts.push(format!("{}:{}:{}", e.file_name().to_string_lossy(), m.len(), mt));
    }
    parts.sort();
    Ok((parts.join("|"), newest / 1000))
}

pub fn list_folders(inbox: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(inbox).map_err(|e| anyhow!("cannot read inbox {}: {e}", inbox.display()))? {
        let e = e?;
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() && !name.starts_with('.') && !name.ends_with("-spectrograms") {
            out.push(p);
        }
    }
    out.sort();
    Ok(out)
}

impl Library {
    pub fn invalidate(&self, folder: &str) {
        self.cache.lock().unwrap().remove(folder);
    }

    /// Analyse (or fetch from cache) a release folder. Blocking: call from spawn_blocking.
    pub fn analyse(&self, dir: &Path, template: &str) -> Result<ReleaseDetail> {
        let folder = dir.file_name().ok_or_else(|| anyhow!("bad folder"))?.to_string_lossy().to_string();
        let (sig, _) = signature(dir)?;
        let key = format!("{folder}\u{0}{template}");
        if let Some(c) = self.cache.lock().unwrap().get(&key) {
            if c.signature == sig {
                return Ok(c.detail.clone());
            }
        }
        let detail = analyse_release(dir, template)?;
        self.cache.lock().unwrap().insert(key, CacheEntry { signature: sig, detail: detail.clone() });
        Ok(detail)
    }

    pub fn scan(&self, inbox: &Path, template: &str) -> Result<Vec<ReleaseSummary>> {
        let mut out = Vec::new();
        for dir in list_folders(inbox)? {
            match self.analyse(&dir, template) {
                Ok(d) => out.push(d.summary),
                Err(e) => {
                    let folder = dir.file_name().unwrap().to_string_lossy().to_string();
                    out.push(ReleaseSummary {
                        id: release_id(&folder),
                        path: dir.display().to_string(),
                        folder_name: folder.clone(),
                        artist: String::new(),
                        album: folder,
                        year: None,
                        format_label: "?".into(),
                        bit_depth: 0,
                        sample_rate: 0,
                        track_count: 0,
                        duration_secs: 0.0,
                        size_bytes: 0,
                        has_cover: false,
                        genres: vec![],
                        issues: vec![Issue { level: Level::Error, message: format!("{e:#}") }],
                        uploaded: vec![],
                        modified: 0,
                    })
                }
            }
        }
        out.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(out)
    }
}

fn cover_files(dir: &Path) -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if p.is_file() && stem == "cover" && matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
                v.push(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    v.sort();
    v
}

pub fn cover_path(dir: &Path) -> Option<PathBuf> {
    cover_files(dir).first().map(|c| dir.join(c))
}

pub fn audio_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_audio(p))
        .collect();
    v.sort();
    Ok(v)
}

fn majority<T: Clone + Eq + std::hash::Hash>(items: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: HashMap<T, usize> = HashMap::new();
    let mut order = Vec::new();
    for i in items {
        if !counts.contains_key(&i) {
            order.push(i.clone());
        }
        *counts.entry(i).or_default() += 1;
    }
    order.into_iter().max_by_key(|i| counts[i])
}

fn album_value(tracks: &[TrackInfo], key: &str) -> Option<String> {
    majority(tracks.iter().filter_map(|t| first_value(&t.tags, key)))
}

pub fn analyse_release(dir: &Path, template: &str) -> Result<ReleaseDetail> {
    let folder = dir.file_name().ok_or_else(|| anyhow!("bad folder"))?.to_string_lossy().to_string();
    let (_, modified) = signature(dir)?;
    let mut issues: Vec<Issue> = Vec::new();
    let mut push = |level: Level, message: String| issues.push(Issue { level, message });

    // --- files & folder structure (check_folder_structure in upbeat) ---
    let covers = cover_files(dir);
    let mut files = Vec::new();
    let mut tracks = Vec::new();
    let mut unexpected = Vec::new();
    let mut size_total = 0u64;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let meta = e.metadata()?;
        size_total += meta.len();
        let kind = if p.is_dir() {
            "folder"
        } else if is_audio(&p) {
            "audio"
        } else if covers.contains(&name) {
            "cover"
        } else {
            "other"
        };
        if kind == "audio" {
            match tags::read_track(&p) {
                Ok(t) => tracks.push(t),
                Err(err) => push(Level::Error, format!("Unreadable audio file {name}: {err:#}")),
            }
        } else if kind != "cover" {
            unexpected.push(name.clone());
        }
        if folder.len() + 1 + name.len() > MAX_PATH_LEN {
            push(Level::Warning, format!("Path longer than {MAX_PATH_LEN} characters: {name}"));
        }
        files.push(FileEntry { name, size_bytes: meta.len(), kind: kind.into() });
    }
    tracks.sort_by(|a, b| (a.disc.unwrap_or(1), a.track.unwrap_or(0), &a.file_name).cmp(&(b.disc.unwrap_or(1), b.track.unwrap_or(0), &b.file_name)));

    let flac_count = files.iter().filter(|f| f.kind == "audio" && is_flac(Path::new(&f.name))).count();
    if flac_count == 0 {
        if tracks.is_empty() {
            push(Level::Error, "No audio files found in the release folder".into());
        } else {
            push(Level::Warning, "MP3-only folder (a transcode) — uploads start from a FLAC release".into());
        }
    }
    match covers.len() {
        0 => push(Level::Error, "No cover image found (cover.jpg / cover.png)".into()),
        1 => {}
        _ => push(Level::Warning, format!("Multiple cover images found: {}", covers.join(", "))),
    }
    if !unexpected.is_empty() {
        push(Level::Warning, format!("Unexpected files: {}", unexpected.join(", ")));
    }
    for t in &tracks {
        if t.file_name.chars().count() > 60 {
            push(Level::Info, format!("File name longer than 60 characters (will be shortened on rename): {}", t.file_name));
        }
    }

    // --- album-level metadata ---
    let album_artist = album_value(&tracks, "ALBUMARTIST").or_else(|| album_value(&tracks, "ARTIST")).unwrap_or_default();
    let album = album_value(&tracks, "ALBUM").unwrap_or_default();
    let date = album_value(&tracks, "DATE").or_else(|| album_value(&tracks, "YEAR")).or_else(|| album_value(&tracks, "ORIGINALDATE"));
    let year = date.as_deref().and_then(|d| d.get(0..4)).and_then(|y| y.parse::<i32>().ok());
    let mut label = album_value(&tracks, "LABEL").or_else(|| album_value(&tracks, "ORGANIZATION")).or_else(|| album_value(&tracks, "PUBLISHER"));
    if let Some(l) = &label {
        let l = l.to_lowercase();
        if l == "[no label]" || l == "[no-label]" {
            label = None;
        }
    }
    let catalog_number = album_value(&tracks, "CATALOGNUMBER");
    let barcode = album_value(&tracks, "BARCODE").or_else(|| album_value(&tracks, "UPC"));
    let mbid = album_value(&tracks, "MUSICBRAINZ_ALBUMID");
    let raw_genres: Vec<String> = {
        let mut g: Vec<String> = Vec::new();
        for t in &tracks {
            for e in t.tags.iter().filter(|e| e.key == "GENRE") {
                for v in &e.values {
                    for part in genre::split_genres(v) {
                        if !g.iter().any(|x| x.eq_ignore_ascii_case(&part)) {
                            g.push(part);
                        }
                    }
                }
            }
        }
        g
    };
    let (mapped, unmapped) = genre::map_genres(&raw_genres);

    if album_artist.is_empty() {
        push(Level::Error, "Missing ALBUMARTIST / ARTIST tag".into());
    }
    if album.is_empty() {
        push(Level::Error, "Missing ALBUM tag".into());
    }
    if year.is_none() {
        push(Level::Error, "Missing or invalid DATE tag".into());
    }
    if raw_genres.is_empty() {
        push(Level::Error, "No GENRE tags found — OPS and RED require at least one tag".into());
    } else if mapped.is_empty() {
        push(Level::Warning, format!("None of the genres map to a known tracker tag: {}", unmapped.join(", ")));
    } else if !unmapped.is_empty() {
        push(Level::Info, format!("Unmapped genres (ignored): {}", unmapped.join(", ")));
    }
    if mbid.is_none() {
        push(Level::Info, "No MusicBrainz album ID tag (description will have no MusicBrainz link)".into());
    }

    let depths: Vec<u8> = tracks.iter().filter_map(|t| t.bit_depth).collect();
    let rates: Vec<u32> = tracks.iter().filter_map(|t| t.sample_rate).collect();
    let bit_depth = depths.iter().copied().max().unwrap_or(16);
    let sample_rate = majority(rates.iter().copied()).unwrap_or(44_100);
    if depths.iter().any(|d| *d != bit_depth) {
        push(Level::Warning, "Tracks have mixed bit depths".into());
    }
    if rates.iter().any(|r| *r != sample_rate) {
        push(Level::Warning, "Tracks have mixed sample rates".into());
    }
    for t in &tracks {
        if t.title.is_empty() || first_value(&t.tags, "TITLE").is_none() {
            push(Level::Warning, format!("{} has no TITLE tag", t.file_name));
        }
        if t.track.is_none() {
            push(Level::Warning, format!("{} has no TRACKNUMBER tag", t.file_name));
        }
    }

    let artists: Vec<String> = album_artist.split(" & ").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let info = ReleaseInfo {
        artists,
        album,
        year,
        date,
        label,
        catalog_number,
        barcode,
        musicbrainz_album_id: mbid,
        raw_genres: raw_genres.clone(),
        tracker_tags: if mapped.is_empty() { raw_genres.iter().map(|g| genre::to_tag_syntax(g)).collect() } else { mapped.clone() },
        bit_depth,
        sample_rate,
        release_type: ReleaseType::guess(tracks.len()),
        media: "WEB".into(),
    };

    let version = source_version(bit_depth);
    let suggested = folder_name(template, &info, version, sample_rate);
    let description = generate_description(&info, &tracks);
    let duration: f64 = tracks.iter().map(|t| t.duration_secs).sum();

    let summary = ReleaseSummary {
        id: release_id(&folder),
        path: dir.display().to_string(),
        folder_name: folder,
        artist: info.artists.join(", "),
        album: info.album.clone(),
        year,
        format_label: if flac_count > 0 { version.label().into() } else { "MP3".into() },
        bit_depth,
        sample_rate,
        track_count: tracks.len(),
        duration_secs: duration,
        size_bytes: size_total,
        has_cover: !covers.is_empty(),
        genres: info.tracker_tags.clone(),
        issues,
        uploaded: vec![],
        modified,
    };
    let spectrograms = Vec::new();
    Ok(ReleaseDetail { summary, info, tracks, files, description, suggested_folder_name: suggested, spectrograms })
}

fn fmt_len(secs: f64) -> String {
    let t = secs.round() as i64;
    format!("{:02}:{:02}", t / 60, t % 60)
}

/// Build the BBCode album description from local data only.
pub fn generate_description(info: &ReleaseInfo, tracks: &[TrackInfo]) -> String {
    let mut d = String::new();
    d.push_str(&format!("[size=2][b]{} - {}[/b][/size]\n", info.artists.join(" & "), info.album));
    if let Some(date) = &info.date {
        match chrono::NaiveDate::parse_from_str(date.get(0..10).unwrap_or(date), "%Y-%m-%d") {
            Ok(nd) => d.push_str(&format!("{}\n\n", nd.format("%B %-d, %Y"))),
            Err(_) => d.push_str(&format!("{}\n\n", info.year.map(|y| y.to_string()).unwrap_or_else(|| date.clone()))),
        }
    } else {
        d.push('\n');
    }
    d.push_str("[size=2][b]Tracklist[/b][/size]\n");
    let discs: Vec<u32> = {
        let mut v: Vec<u32> = tracks.iter().map(|t| t.disc.unwrap_or(1)).collect();
        v.dedup();
        v
    };
    let multi = discs.len() > 1;
    let mut total = 0.0;
    let mut current_disc = None;
    let mut n = 0;
    for t in tracks {
        let disc = t.disc.unwrap_or(1);
        if current_disc != Some(disc) {
            current_disc = Some(disc);
            n = 0;
            if multi {
                d.push_str(&format!("{}[b]Disc {disc}[/b]\n", if total > 0.0 { "\n" } else { "" }));
            }
        }
        n += 1;
        let num = t.track.unwrap_or(n);
        let mut title = t.title.clone();
        let various = info.artists.iter().any(|a| a.eq_ignore_ascii_case("various artists"));
        if various && !t.artist.is_empty() {
            title = format!("{} - {}", t.artist, title);
        }
        d.push_str(&format!("[b]{num}.[/b] {title} [i]({})[/i]\n", fmt_len(t.duration_secs)));
        total += t.duration_secs;
    }
    d.push_str(&format!("\n[b]Total length:[/b] {}\n", fmt_len(total)));

    let mut links = Vec::new();
    if let Some(id) = &info.musicbrainz_album_id {
        links.push(format!("[url=https://musicbrainz.org/release/{id}]MusicBrainz[/url]"));
    }
    let known = [
        ("deezer.com", "Deezer"),
        ("music.apple.com", "Apple Music"),
        ("tidal.com", "Tidal"),
        ("spotify.com", "Spotify"),
        ("youtube.com", "YouTube"),
        ("bandcamp.com", "Bandcamp"),
        ("discogs.com", "Discogs"),
        ("qobuz.com", "Qobuz"),
    ];
    let mut seen = std::collections::HashSet::new();
    for t in tracks.iter().take(1) {
        for e in &t.tags {
            for v in &e.values {
                let v = v.trim();
                if !(v.starts_with("http://") || v.starts_with("https://")) || v.contains(char::is_whitespace) {
                    continue;
                }
                if let Some((_, name)) = known.iter().find(|(dom, _)| v.contains(dom)) {
                    if seen.insert(*name) {
                        links.push(format!("[url={v}]{name}[/url]"));
                    }
                }
            }
        }
    }
    if !links.is_empty() {
        d.push_str("\nMore information: ");
        d.push_str(&links.join(" | "));
    }
    d
}

/// Rename the files and folder of a release to the final upload layout.
/// Returns the new folder path.
pub fn rename_release(dir: &Path, new_name: &str) -> Result<PathBuf> {
    safe_name(new_name)?;
    // Shorten long file names, keeping the extension (upbeat's 60 char rule).
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if name.chars().count() > 60 && p.is_file() {
            let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let stem: String = p.file_stem().unwrap().to_string_lossy().chars().take(60 - ext.len()).collect();
            let target = p.with_file_name(format!("{}{}", stem.trim_end(), ext));
            if !target.exists() {
                std::fs::rename(&p, target)?;
            }
        }
    }
    let target = dir.parent().ok_or_else(|| anyhow!("no parent"))?.join(new_name);
    if target == dir {
        return Ok(target);
    }
    if target.exists() {
        bail!("a folder named {new_name:?} already exists");
    }
    std::fs::rename(dir, &target)?;
    Ok(target)
}

/// Render a file-name pattern for a track (Picard-style "rename files").
pub fn render_track_name(pattern: &str, t: &TrackInfo, info: &ReleaseInfo, total_discs: usize) -> String {
    let ext = Path::new(&t.file_name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let key = &after[..end];
        let val = match key.to_lowercase().as_str() {
            "track" | "tracknumber" => format!("{:02}", t.track.unwrap_or(0)),
            "disc" | "discnumber" => t.disc.unwrap_or(1).to_string(),
            "disc_prefix" => if total_discs > 1 { format!("{}-", t.disc.unwrap_or(1)) } else { String::new() },
            "title" => t.title.clone(),
            "artist" => t.artist.clone(),
            "albumartist" => info.artists.join(" & "),
            "album" => info.album.clone(),
            "year" => info.year.map(|y| y.to_string()).unwrap_or_default(),
            other => first_value(&t.tags, &other.to_uppercase()).unwrap_or_default(),
        };
        out.push_str(&val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    let mut stem = sanitize_file_name(&out);
    let max = 60usize.saturating_sub(ext.len() + 1);
    if stem.chars().count() > max {
        stem = stem.chars().take(max).collect::<String>().trim_end().to_string();
    }
    format!("{stem}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_roundtrip() {
        let f = "Artist - Album (2020) {Web} [FLAC 24bit - 96kHz]";
        assert_eq!(folder_from_id(&release_id(f)).unwrap(), f);
        assert!(folder_from_id(&release_id("../etc")).is_err());
    }

    #[test]
    fn folder_template() {
        let info = ReleaseInfo {
            artists: vec!["A".into(), "B".into()],
            album: "Who: Me?".into(),
            year: Some(2021),
            ..Default::default()
        };
        assert_eq!(
            folder_name(common::DEFAULT_FOLDER_TEMPLATE, &info, Version::Flac24, 44_100),
            "A, B - Who Me (2021) {Web} [FLAC 24bit - 44.1kHz]"
        );
        assert_eq!(target_rate(96_000), 48_000);
        assert_eq!(target_rate(88_200), 44_100);
        assert_eq!(target_rate(44_100), 44_100);
    }
}
