//! Types shared between the upbeat-web server and the WASM front-end.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Folder scanned for releases ready to process (`directory` in upbeat).
    pub inbox_dir: String,
    /// Folder that processed releases and .torrent files are copied to (`destination` in upbeat).
    pub output_dir: String,
    /// Optional folder that a copy of every created .torrent is dropped into (torrent client watch dir).
    pub watch_dir: String,

    pub ops_url: String,
    pub ops_api_key: String,
    pub ops_passkey: String,
    pub ops_announce: String,
    pub red_url: String,
    pub red_api_key: String,
    pub red_passkey: String,
    pub red_announce: String,
    pub imgbb_key: String,
    pub ptpimg_key: String,

    pub transcode_16bit_flac: bool,
    pub transcode_320: bool,
    pub transcode_v0: bool,
    pub skip_flac16_upload: bool,
    pub skip_flac24_upload: bool,
    pub dry_run: bool,
    pub rename_folder: bool,
    pub move_to_output: bool,
    pub verify_flac: bool,

    pub default_tracker: Tracker,
    pub default_image_host: ImageHost,
    pub folder_template: String,
    pub max_concurrent_jobs: u32,

    pub spectrogram_zoom_start: String,
    pub spectrogram_zoom_duration: String,

    pub tidal_download_dir: String,
    pub tidal_pip_spec: String,

    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            inbox_dir: "/music/inbox".into(),
            output_dir: "/music/output".into(),
            watch_dir: String::new(),
            ops_url: "https://orpheus.network".into(),
            ops_api_key: String::new(),
            ops_passkey: String::new(),
            ops_announce: "https://home.opsfet.ch/{passkey}/announce".into(),
            red_url: "https://redacted.sh".into(),
            red_api_key: String::new(),
            red_passkey: String::new(),
            red_announce: "https://flacsfor.me/{passkey}/announce".into(),
            imgbb_key: String::new(),
            ptpimg_key: String::new(),
            transcode_16bit_flac: true,
            transcode_320: true,
            transcode_v0: true,
            skip_flac16_upload: false,
            skip_flac24_upload: false,
            dry_run: true,
            rename_folder: true,
            move_to_output: true,
            verify_flac: true,
            default_tracker: Tracker::Ops,
            default_image_host: ImageHost::Ptpimg,
            folder_template: DEFAULT_FOLDER_TEMPLATE.into(),
            max_concurrent_jobs: 2,
            spectrogram_zoom_start: "1:00".into(),
            spectrogram_zoom_duration: "0:02".into(),
            tidal_download_dir: "/music/inbox".into(),
            tidal_pip_spec: DEFAULT_TIDAL_PIP_SPEC.into(),
            theme: "dark".into(),
        }
    }
}

/// Maintained fork; upstream tidal-dl-ng was removed from PyPI and GitHub.
pub const DEFAULT_TIDAL_PIP_SPEC: &str = "git+https://github.com/r3ferrei/tidal-dl-ng-1.git";

pub const DEFAULT_FOLDER_TEMPLATE: &str =
    "{artist} - {album} ({year}) {{Web}} [{version} - {sample_rate}kHz]";

// ---------------------------------------------------------------------------
// Enumerations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum Tracker {
    #[default]
    Ops,
    Red,
    Both,
}

impl Tracker {
    pub fn label(&self) -> &'static str {
        match self {
            Tracker::Ops => "OPS",
            Tracker::Red => "RED",
            Tracker::Both => "OPS + RED",
        }
    }
    pub fn expand(&self) -> Vec<Tracker> {
        match self {
            Tracker::Both => vec![Tracker::Ops, Tracker::Red],
            t => vec![*t],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ImageHost {
    #[default]
    Ptpimg,
    Imgbb,
    None,
}

impl ImageHost {
    pub fn label(&self) -> &'static str {
        match self {
            ImageHost::Ptpimg => "PTPImg",
            ImageHost::Imgbb => "ImgBB",
            ImageHost::None => "Skip",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum CoverSource {
    /// Upload the local cover.jpg
    #[default]
    Local,
    /// Look up the hi-res Apple Music artwork by barcode (only at upload time).
    HiRes,
    /// Use the URL in `cover_url` as-is.
    Url,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Version {
    Flac24,
    Flac16,
    Mp3320,
    Mp3V0,
}

impl Version {
    pub const ALL: [Version; 4] = [Version::Flac24, Version::Flac16, Version::Mp3320, Version::Mp3V0];
    pub fn label(&self) -> &'static str {
        match self {
            Version::Flac24 => "FLAC 24bit",
            Version::Flac16 => "FLAC 16bit",
            Version::Mp3320 => "MP3 320",
            Version::Mp3V0 => "MP3 V0",
        }
    }
    pub fn format(&self) -> &'static str {
        match self {
            Version::Flac24 | Version::Flac16 => "FLAC",
            _ => "MP3",
        }
    }
    pub fn bitrate(&self) -> &'static str {
        match self {
            Version::Flac24 => "24bit Lossless",
            Version::Flac16 => "Lossless",
            Version::Mp3320 => "320",
            Version::Mp3V0 => "V0 (VBR)",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ReleaseType {
    #[default]
    Album,
    Soundtrack,
    EP,
    Anthology,
    Compilation,
    Single,
    LiveAlbum,
    Remix,
    Bootleg,
    Interview,
    Mixtape,
    DJMix,
    ConcertRecording,
    Unknown,
}

impl ReleaseType {
    pub const ALL: [ReleaseType; 14] = [
        ReleaseType::Album,
        ReleaseType::Soundtrack,
        ReleaseType::EP,
        ReleaseType::Anthology,
        ReleaseType::Compilation,
        ReleaseType::Single,
        ReleaseType::LiveAlbum,
        ReleaseType::Remix,
        ReleaseType::Bootleg,
        ReleaseType::Interview,
        ReleaseType::Mixtape,
        ReleaseType::DJMix,
        ReleaseType::ConcertRecording,
        ReleaseType::Unknown,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ReleaseType::Album => "Album",
            ReleaseType::Soundtrack => "Soundtrack",
            ReleaseType::EP => "EP",
            ReleaseType::Anthology => "Anthology",
            ReleaseType::Compilation => "Compilation",
            ReleaseType::Single => "Single",
            ReleaseType::LiveAlbum => "Live Album",
            ReleaseType::Remix => "Remix",
            ReleaseType::Bootleg => "Bootleg",
            ReleaseType::Interview => "Interview",
            ReleaseType::Mixtape => "Mixtape",
            ReleaseType::DJMix => "DJ Mix",
            ReleaseType::ConcertRecording => "Concert Recording",
            ReleaseType::Unknown => "Unknown",
        }
    }

    pub fn from_label(s: &str) -> Option<ReleaseType> {
        ReleaseType::ALL.iter().copied().find(|r| r.label() == s)
    }

    /// Release-type codes used by the OPS upload form.
    pub fn ops_code(&self) -> &'static str {
        match self {
            ReleaseType::Album => "1",
            ReleaseType::Soundtrack => "3",
            ReleaseType::EP => "5",
            ReleaseType::Anthology => "6",
            ReleaseType::Compilation => "7",
            ReleaseType::Single => "9",
            ReleaseType::LiveAlbum => "11",
            ReleaseType::Remix => "13",
            ReleaseType::Bootleg => "14",
            ReleaseType::Interview => "15",
            ReleaseType::Mixtape => "16",
            ReleaseType::DJMix => "17",
            ReleaseType::ConcertRecording => "18",
            ReleaseType::Unknown => "21",
        }
    }

    /// Release-type codes used by the RED upload form.
    pub fn red_code(&self) -> &'static str {
        match self {
            ReleaseType::DJMix => "19",
            other => other.ops_code(),
        }
    }

    /// Default guess based on track count (same heuristic as upbeat).
    pub fn guess(track_count: usize) -> ReleaseType {
        match track_count {
            1..=2 => ReleaseType::Single,
            3..=5 => ReleaseType::EP,
            _ => ReleaseType::Album,
        }
    }
}

// ---------------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Issue {
    pub level: Level,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReleaseSummary {
    pub id: String,
    pub folder_name: String,
    pub path: String,
    pub artist: String,
    pub album: String,
    pub year: Option<i32>,
    pub format_label: String,
    pub bit_depth: u8,
    pub sample_rate: u32,
    pub track_count: usize,
    pub duration_secs: f64,
    pub size_bytes: u64,
    pub has_cover: bool,
    pub genres: Vec<String>,
    pub issues: Vec<Issue>,
    pub uploaded: Vec<String>,
    pub modified: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ReleaseInfo {
    pub artists: Vec<String>,
    pub album: String,
    pub year: Option<i32>,
    pub date: Option<String>,
    pub label: Option<String>,
    pub catalog_number: Option<String>,
    pub barcode: Option<String>,
    pub musicbrainz_album_id: Option<String>,
    pub raw_genres: Vec<String>,
    pub tracker_tags: Vec<String>,
    pub bit_depth: u8,
    pub sample_rate: u32,
    pub release_type: ReleaseType,
    pub media: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TagEntry {
    pub key: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PictureInfo {
    pub kind: String,
    pub mime: String,
    pub size: usize,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackInfo {
    pub file_name: String,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub title: String,
    pub artist: String,
    pub duration_secs: f64,
    pub bit_depth: Option<u8>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub size_bytes: u64,
    pub format: String,
    pub tags: Vec<TagEntry>,
    pub pictures: Vec<PictureInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub size_bytes: u64,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReleaseDetail {
    pub summary: ReleaseSummary,
    pub info: ReleaseInfo,
    pub tracks: Vec<TrackInfo>,
    pub files: Vec<FileEntry>,
    pub description: String,
    pub suggested_folder_name: String,
    pub spectrograms: Vec<SpectrogramInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpectrogramInfo {
    pub file_name: String,
    pub full_ready: bool,
    pub zoom_ready: bool,
}

// ---------------------------------------------------------------------------
// Tag editing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TagOp {
    /// Replace all values of `key` with `values` (empty = delete).
    Set { key: String, values: Vec<String> },
    /// Remove `key` entirely.
    Remove { key: String },
    /// Rename a tag key, keeping its values.
    Rename { from: String, to: String },
    /// Remove every embedded picture.
    RemovePictures,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TagEditRequest {
    /// File names (relative to the release folder). Empty = all audio files.
    pub files: Vec<String>,
    pub ops: Vec<TagOp>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RenameFilesRequest {
    pub pattern: String,
    pub apply: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RenamePreview {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RenameFolderRequest {
    pub name: String,
}

// ---------------------------------------------------------------------------
// Upload
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadMetadata {
    pub artists: Vec<String>,
    pub title: String,
    pub year: i32,
    pub release_type: ReleaseType,
    pub media: String,
    pub label: String,
    pub catalog_number: String,
    pub tags: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VersionPlan {
    pub version: Version,
    pub create: bool,
    pub upload: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadRequest {
    pub tracker: Tracker,
    pub image_host: ImageHost,
    pub cover_source: CoverSource,
    pub cover_url: String,
    pub versions: Vec<VersionPlan>,
    pub rename_folder: bool,
    pub move_to_output: bool,
    pub verify_flac: bool,
    pub dry_run: bool,
    pub metadata: UploadMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadRecord {
    pub id: i64,
    pub job_id: Option<i64>,
    pub created_at: String,
    pub tracker: String,
    pub artist: String,
    pub title: String,
    pub version: String,
    pub dry_run: bool,
    pub success: bool,
    pub url: Option<String>,
    pub torrent_path: Option<String>,
    pub cover_url: Option<String>,
    pub error: Option<String>,
    pub form: Vec<(String, String)>,
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum JobKind {
    Upload,
    Spectrograms,
    Verify,
    Transcode,
    Torrent,
    Tidal,
    TidalInstall,
}

impl JobKind {
    pub fn label(&self) -> &'static str {
        match self {
            JobKind::Upload => "Process & upload",
            JobKind::Spectrograms => "Spectrograms",
            JobKind::Verify => "FLAC verify",
            JobKind::Transcode => "Transcode",
            JobKind::Torrent => "Torrent",
            JobKind::Tidal => "tidal-dl-ng",
            JobKind::TidalInstall => "Install tidal-dl-ng",
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            JobKind::Upload => "upload",
            JobKind::Spectrograms => "spectrograms",
            JobKind::Verify => "verify",
            JobKind::Transcode => "transcode",
            JobKind::Torrent => "torrent",
            JobKind::Tidal => "tidal",
            JobKind::TidalInstall => "tidal_install",
        }
    }
    pub fn parse(s: &str) -> Option<JobKind> {
        [
            JobKind::Upload,
            JobKind::Spectrograms,
            JobKind::Verify,
            JobKind::Transcode,
            JobKind::Torrent,
            JobKind::Tidal,
            JobKind::TidalInstall,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Succeeded => "succeeded",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Interrupted => "interrupted",
        }
    }
    pub fn parse(s: &str) -> JobStatus {
        match s {
            "queued" => JobStatus::Queued,
            "running" => JobStatus::Running,
            "succeeded" => JobStatus::Succeeded,
            "failed" => JobStatus::Failed,
            "cancelled" => JobStatus::Cancelled,
            _ => JobStatus::Interrupted,
        }
    }
    pub fn is_active(&self) -> bool {
        matches!(self, JobStatus::Queued | JobStatus::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub id: i64,
    pub kind: JobKind,
    pub title: String,
    pub status: JobStatus,
    pub progress: f32,
    pub step: String,
    pub release_id: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobLog {
    pub job_id: i64,
    pub ts: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobDetail {
    pub job: Job,
    pub logs: Vec<JobLog>,
}

/// Server-sent event payloads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Job { job: Job },
    Log { log: JobLog },
    ReleasesChanged,
    UploadRecorded,
}

// ---------------------------------------------------------------------------
// Misc
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolStatus {
    pub name: String,
    pub available: bool,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SystemStatus {
    pub version: String,
    pub tools: Vec<ToolStatus>,
    pub inbox_ok: bool,
    pub output_ok: bool,
    pub data_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Stats {
    pub releases: usize,
    pub active_jobs: usize,
    pub jobs_total: i64,
    pub uploads_total: i64,
    pub uploads_live: i64,
    pub failed_jobs: i64,
}

/// Messages from the browser to the tidal-dl-ng terminal socket.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermIn {
    Run { args: String },
    Input { data: String },
    Kill,
    Clear,
}

/// Messages from the server to the terminal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermOut {
    Output { data: String },
    Started { command: String, job_id: i64 },
    Exit { code: i32 },
    State { running: bool, command: Option<String>, installed: bool },
    Cleared,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApiError {
    pub error: String,
}

pub fn format_duration(secs: f64) -> String {
    let total = secs.round() as i64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_bytes(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}
