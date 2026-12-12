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

/// Extensions that mark a folder as holding music. Only FLAC and MP3 are
/// processed; the rest are recognised so the release still shows up with a
/// clear "unsupported format" error instead of silently disappearing.
pub const MUSIC_EXTS: [&str; 10] = ["flac", "mp3", "m4a", "aac", "alac", "wav", "aif", "aiff", "ogg", "opus"];
/// How deep to look below the inbox for release folders (e.g. tidal-dl-ng's `Albums/<release>`).
const DISCOVER_DEPTH: usize = 4;
/// How deep to look inside a release (disc folders, scans, …).
const RELEASE_DEPTH: usize = 4;

/// A release is identified by its path relative to the inbox (`/`-separated),
/// so nested releases such as `Albums/Artist - Album` are addressable.
pub fn release_id(rel_path: &str) -> String {
    URL_SAFE_NO_PAD.encode(rel_path.as_bytes())
}

pub fn folder_from_id(id: &str) -> Result<String> {
    let bytes = URL_SAFE_NO_PAD.decode(id).map_err(|_| anyhow!("invalid release id"))?;
    let name = String::from_utf8(bytes).map_err(|_| anyhow!("invalid release id"))?;
    safe_rel_path(&name)?;
    Ok(name)
}

/// `/`-separated path of `path` relative to `base`.
pub fn rel_path(base: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(base).unwrap_or(path);
    rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/")
}

/// Accept a relative path (`a/b/c.flac`) that cannot escape the directory it is joined onto.
pub fn safe_rel_path(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        bail!("invalid path {path:?}");
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            bail!("invalid path {path:?}");
        }
    }
    Ok(())
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Folders that never hold release content (our own scratch dirs, hidden dirs).
fn skip_dir(name: &str) -> bool {
    is_hidden(name) || name.ends_with("-spectrograms")
}

pub fn is_music_like(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| MUSIC_EXTS.contains(&e.to_lowercase().as_str())).unwrap_or(false)
}

/// `CD1`, `CD 2`, `Disc 1`, `Disk02`, `Vol. 3`, `Part 1`…
pub fn is_disc_dir(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    for prefix in ["cd", "disc", "disk", "volume", "vol", "part"] {
        if let Some(rest) = n.strip_prefix(prefix) {
            let rest = rest.trim_start_matches(|c: char| c == '.' || c == ' ' || c == '_' || c == '-');
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return true;
            }
        }
    }
    false
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter(|e| !skip_dir(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn has_music_direct(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten().any(|e| {
                let p = e.path();
                !is_hidden(&e.file_name().to_string_lossy()) && p.is_file() && is_music_like(&p)
            })
        })
        .unwrap_or(false)
}

/// A folder is a release if it holds music itself, or through disc folders.
fn is_release_dir(dir: &Path) -> bool {
    has_music_direct(dir)
        || subdirs(dir).iter().any(|s| is_disc_dir(&s.file_name().unwrap_or_default().to_string_lossy()) && has_music_direct(s))
}

fn discover_in(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if is_release_dir(dir) {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= DISCOVER_DEPTH {
        return;
    }
    for sub in subdirs(dir) {
        discover_in(&sub, depth + 1, out);
    }
}

/// Every release folder in the inbox, at any depth. Container folders such as
/// tidal-dl-ng's `Albums/` are looked through; a top-level folder that contains
/// no release at all is still listed so the user can see (and clean up) it.
pub fn discover(inbox: &Path) -> Result<Vec<PathBuf>> {
    if !inbox.is_dir() {
        bail!("cannot read inbox {}", inbox.display());
    }
    let mut out = Vec::new();
    for top in subdirs(inbox) {
        let before = out.len();
        discover_in(&top, 0, &mut out);
        if out.len() == before {
            out.push(top);
        }
    }
    Ok(out)
}

/// One file or folder inside a release.
pub struct Entry {
    pub rel: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub len: u64,
    pub mtime_ms: i64,
}

/// Everything inside a release folder (recursively, hidden files skipped), sorted by path.
pub fn release_entries(dir: &Path) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let walker = walkdir::WalkDir::new(dir)
        .min_depth(1)
        .max_depth(RELEASE_DEPTH)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            if e.file_type().is_dir() { !skip_dir(&n) } else { !is_hidden(&n) }
        });
    for e in walker {
        let e = e?;
        let m = e.metadata()?;
        let mtime_ms = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        out.push(Entry { rel: rel_path(dir, e.path()), path: e.path().to_path_buf(), is_dir: m.is_dir(), len: m.len(), mtime_ms });
    }
    Ok(out)
}

/// Reject anything that is not a single path component.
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

/// Change-detection key for a release: every file and folder below it (not just
/// the top level), with size and mtime.
fn signature(dir: &Path) -> Result<(String, i64)> {
    let mut parts = Vec::new();
    let mut newest = std::fs::metadata(dir)?
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    for e in release_entries(dir)? {
        newest = newest.max(e.mtime_ms);
        parts.push(format!("{}:{}:{}", e.rel, if e.is_dir { 0 } else { e.len }, e.mtime_ms));
    }
    Ok((parts.join("|"), newest / 1000))
}

impl Library {
    /// Drop cached analyses for a release (keyed by its inbox-relative path).
    pub fn invalidate(&self, rel: &str) {
        let prefix = format!("{rel}\u{0}");
        self.cache.lock().unwrap().retain(|k, _| !k.starts_with(&prefix));
    }

    /// Analyse (or fetch from cache) a release folder. Blocking: call from spawn_blocking.
    /// `rel` is the release's path relative to the inbox (its identity).
    pub fn analyse(&self, dir: &Path, rel: &str, template: &str) -> Result<ReleaseDetail> {
        let (sig, _) = signature(dir)?;
        let key = format!("{rel}\u{0}{template}");
        if let Some(c) = self.cache.lock().unwrap().get(&key) {
            if c.signature == sig {
                return Ok(c.detail.clone());
            }
        }
        let detail = analyse_release(dir, rel, template)?;
        self.cache.lock().unwrap().insert(key, CacheEntry { signature: sig, detail: detail.clone() });
        Ok(detail)
    }

    pub fn scan(&self, inbox: &Path, template: &str) -> Result<Vec<ReleaseSummary>> {
        let mut out = Vec::new();
        for dir in discover(inbox)? {
            let rel = rel_path(inbox, &dir);
            match self.analyse(&dir, &rel, template) {
                Ok(d) => out.push(d.summary),
                Err(e) => {
                    let folder = dir.file_name().unwrap().to_string_lossy().to_string();
                    out.push(ReleaseSummary {
                        id: release_id(&rel),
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

/// FLAC/MP3 files anywhere in the release (disc folders included), sorted by path.
pub fn audio_files(dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(release_entries(dir)?.into_iter().filter(|e| !e.is_dir && is_audio(&e.path)).map(|e| e.path).collect())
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

pub fn analyse_release(dir: &Path, rel: &str, template: &str) -> Result<ReleaseDetail> {
    let folder = dir.file_name().ok_or_else(|| anyhow!("bad folder"))?.to_string_lossy().to_string();
    let (_, modified) = signature(dir)?;
    let mut issues: Vec<Issue> = Vec::new();
    let mut push = |level: Level, message: String| issues.push(Issue { level, message });

    // --- files & folder structure (check_folder_structure in upbeat) ---
    let covers = cover_files(dir);
    let mut files = Vec::new();
    let mut tracks = Vec::new();
    let mut unexpected = Vec::new();
    let mut unsupported = Vec::new();
    let mut size_total = 0u64;
    // File names are paths relative to the release folder (`CD1/01 Track.flac`).
    for e in release_entries(dir)? {
        let name = e.rel.clone();
        if e.is_dir {
            files.push(FileEntry { name, size_bytes: 0, kind: "folder".into() });
            continue;
        }
        size_total += e.len;
        let kind = if is_audio(&e.path) {
            "audio"
        } else if covers.contains(&name) {
            "cover"
        } else if is_music_like(&e.path) {
            "unsupported"
        } else {
            "other"
        };
        match kind {
            "audio" => match tags::read_track(&e.path) {
                Ok(mut t) => {
                    t.file_name = name.clone();
                    tracks.push(t)
                }
                Err(err) => push(Level::Error, format!("Unreadable audio file {name}: {err:#}")),
            },
            "unsupported" => unsupported.push(name.clone()),
            "other" => unexpected.push(name.clone()),
            _ => {}
        }
        if folder.chars().count() + 1 + name.chars().count() > MAX_PATH_LEN {
            push(Level::Warning, format!("Path longer than {MAX_PATH_LEN} characters: {name}"));
        }
        files.push(FileEntry { name, size_bytes: e.len, kind: kind.into() });
    }
    if !unsupported.is_empty() {
        let mut exts: Vec<String> = unsupported
            .iter()
            .filter_map(|n| Path::new(n).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())))
            .collect();
        exts.sort();
        exts.dedup();
        push(
            Level::Error,
            format!(
                "{} file(s) in an unsupported format ({}) — uploads need FLAC. From tidal-dl-ng this means either a lossy quality_audio setting (use HI_RES_LOSSLESS or LOSSLESS) or lossless audio left inside MP4 because path_binary_ffmpeg was unset (upbeat-web now sets it automatically); delete and download again",
                unsupported.len(),
                exts.join(", ")
            ),
        );
    }
    tracks.sort_by(|a, b| (a.disc.unwrap_or(1), a.track.unwrap_or(0), &a.file_name).cmp(&(b.disc.unwrap_or(1), b.track.unwrap_or(0), &b.file_name)));

    let flac_count = files.iter().filter(|f| f.kind == "audio" && is_flac(Path::new(&f.name))).count();
    if flac_count == 0 {
        if tracks.is_empty() {
            if unsupported.is_empty() {
                push(Level::Error, "No audio files found in the release folder".into());
            }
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
        let base = Path::new(&t.file_name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if base.chars().count() > 60 {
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

    // Tag checks only make sense once there are readable tracks; otherwise the
    // missing-audio / unsupported-format error above says what is wrong.
    let has_tracks = !tracks.is_empty();
    if has_tracks && album_artist.is_empty() {
        push(Level::Error, "Missing ALBUMARTIST / ARTIST tag".into());
    }
    if has_tracks && album.is_empty() {
        push(Level::Error, "Missing ALBUM tag".into());
    }
    if has_tracks && year.is_none() {
        push(Level::Error, "Missing or invalid DATE tag".into());
    }
    if !has_tracks {
    } else if raw_genres.is_empty() {
        push(Level::Error, "No GENRE tags found — OPS and RED require at least one tag".into());
    } else if mapped.is_empty() {
        push(Level::Warning, format!("None of the genres map to a known tracker tag: {}", unmapped.join(", ")));
    } else if !unmapped.is_empty() {
        push(Level::Info, format!("Unmapped genres (ignored): {}", unmapped.join(", ")));
    }
    if has_tracks && mbid.is_none() {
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
        id: release_id(rel),
        path: dir.display().to_string(),
        // untagged folders still need a readable title in the library
        album: if info.album.is_empty() { folder.clone() } else { info.album.clone() },
        folder_name: folder,
        artist: info.artists.join(", "),
        year,
        format_label: if tracks.is_empty() {
            "No audio".into()
        } else if flac_count > 0 {
            version.label().into()
        } else {
            "MP3".into()
        },
        bit_depth: if tracks.is_empty() { 0 } else { bit_depth },
        sample_rate: if tracks.is_empty() { 0 } else { sample_rate },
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
    for e in release_entries(dir)? {
        let p = e.path;
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if name.chars().count() > 60 && !e.is_dir {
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
        let nested = "Albums/Artist - Album";
        assert_eq!(folder_from_id(&release_id(nested)).unwrap(), nested);
    }

    #[test]
    fn rel_paths_cannot_escape() {
        for ok in ["a.flac", "CD1/01.flac", "Albums/X/CD 2/03 - y.flac"] {
            assert!(safe_rel_path(ok).is_ok(), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a//b", "./a", "a/.", "a\\b", "a\0b"] {
            assert!(safe_rel_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn disc_folders() {
        for yes in ["CD1", "cd 2", "Disc 1", "DISK02", "Vol. 3", "Volume 4", "Part_1", "CD1 - Live"] {
            assert!(is_disc_dir(yes), "{yes}");
        }
        for no in ["Scans", "Artwork", "CD", "Discography", "Albums", "Covers 1"] {
            assert!(!is_disc_dir(no), "{no}");
        }
    }

    #[test]
    fn discovers_nested_releases() {
        let root = std::env::temp_dir().join(format!("upbeat-discover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let touch = |p: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        touch("Albums/A - One/01. a.flac");
        touch("Albums/A - One/cover.jpg");
        touch("Albums/B - Two/1-01. b.flac");
        touch("Multi/CD1/01.flac");
        touch("Multi/CD2/01.flac");
        touch("Multi/Scans/front.jpg");
        touch("Flat/01.mp3");
        touch("Lossy/01.m4a");
        touch(".hidden/01.flac");
        touch("Flat-spectrograms/x.png");
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        let found: Vec<String> = discover(&root).unwrap().iter().map(|p| rel_path(&root, p)).collect();
        assert_eq!(found, ["Albums/A - One", "Albums/B - Two", "Empty", "Flat", "Lossy", "Multi"]);

        let entries: Vec<String> = release_entries(&root.join("Multi")).unwrap().into_iter().map(|e| e.rel).collect();
        assert_eq!(entries, ["CD1", "CD1/01.flac", "CD2", "CD2/01.flac", "Scans", "Scans/front.jpg"]);
        let audio: Vec<String> = audio_files(&root.join("Multi")).unwrap().iter().map(|p| rel_path(&root, p)).collect();
        assert_eq!(audio, ["Multi/CD1/01.flac", "Multi/CD2/01.flac"]);
        let _ = std::fs::remove_dir_all(&root);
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
