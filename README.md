# upbeat-web

A self-hosted web app version of [upbeat](https://github.com/nate34k/upbeat), written entirely in Rust:
an **axum** server and a **Leptos** (WebAssembly) front-end, compiled into one binary and shipped as a Docker image.

It takes WEB releases from an inbox folder and prepares them for OPS and RED. It verifies the files,
lets you edit the tags, renders the spectrograms, transcodes, builds the torrents, hosts the cover, uploads,
and keeps a history of everything it did.

## What's in it

| | |
|---|---|
| **Everything upbeat does** | Scan the inbox · validate folder structure (cover / FLAC / unexpected files) · `flac -t` verification, fixing unset MD5s · folder rename from a template · FLAC 24→16, MP3 320 and V0 transcodes · private torrents with `source` set · cover to PTPImg / ImgBB (local file, Apple Music hi-res via barcode, or URL) · OPS and RED upload with release type, label, catalog number or barcode, and tags · dry run · copy to the destination folder · skip-16/24-bit upload options |
| **Tag editor (Picard-style)** | Select one or more tracks, then add, change or delete any tag across the selection. Multi-value tags, "multiple values" merging, tag order preserved, embedded artwork removal, and renaming files from a pattern built from tags. Writes go straight to the files. |
| **Spectrograms** | Full and zoomed spectrograms for every track, made locally with SoX, cached, and shown in a lightbox (←/→ to step, Z to switch zoom). Uploads ask you to confirm you have reviewed them, just as upbeat did. |
| **tidal-dl-ng** | A real terminal (PTY over WebSocket, with ANSI colours and progress bars) running the tidal-dl-ng CLI inside the container. One-click buttons for login, download URL, favourites and config. Downloads land in the inbox. |
| **Offline until upload** | The description (tracklist, durations, date, links) is built from local tags. No MusicBrainz or Apple lookups happen while you browse. The only code that opens network connections is `crates/server/src/remote.rs`, and only the upload job calls it. The front-end loads nothing from a CDN. |
| **Persistent settings** | All configuration lives in the UI and is stored in SQLite under `/data`. |
| **Memory & history** | Every job (and its full log) and every upload is stored: tracker, version, URL, the exact form fields sent, and errors. |
| **Async** | Jobs run on tokio with a configurable number running at once. Inside a job, tracks are verified, transcoded and graphed in parallel. Two jobs never touch the same release at the same time. Jobs can be cancelled, and live progress and logs stream to the browser over SSE. |

## Quick start (Docker)

```yaml
# docker-compose.yml
services:
  upbeat:
    image: ghcr.io/nate34k/upbeat-web:latest
    restart: unless-stopped
    ports: ["8080:8080"]
    volumes:
      - ./data:/data
      - /path/to/inbox:/music/inbox
      - /path/to/output:/music/output
```

```sh
docker compose up -d
# open http://localhost:8080 → Settings → add your API keys / passkeys
```

`/data` holds the database (settings, jobs, upload history), the spectrogram cache, the generated
`.torrent` files, the tidal-dl-ng login (`/data/home`) and any runtime-installed tidal-dl-ng (`/data/venv`).

> **Security:** upbeat-web has no login of its own, and it holds tracker API keys and a terminal.
> Keep it on your LAN or put it behind a reverse proxy that handles authentication.

### tidal-dl-ng

Upstream tidal-dl-ng was removed from PyPI and GitHub, so upbeat-web uses the maintained fork
[r3ferrei/tidal-dl-ng-1](https://github.com/r3ferrei/tidal-dl-ng-1) (needs Python 3.12, which the
Ubuntu 24.04 image provides). It is baked into the Docker image by default.

* use another source at build time: `docker build --build-arg TIDAL_DL_NG_SPEC="git+https://…" .`
  (the GitHub workflow reads the repository variable `TIDAL_DL_NG_SPEC`, falling back to the fork), or
  pass `TIDAL_DL_NG_SPEC=""` to leave it out;
* install or update at runtime: **Settings → tidal-dl-ng → pip package spec → Install / update**.
  It goes into a persistent virtualenv in `/data/venv` and takes precedence over the bundled copy.

The fork has a couple of bugs that upbeat-web patches (`crates/server/tidal_patch.py`): a bare
`config` import that crashes the CLI on start, and a crash when an album cover fails to download
(a DNS or network hiccup) that discarded the already downloaded track. The patch runs at image
build, after an in-app install, and before the first tidal-dl-ng command of each app start, so
existing installs are repaired without reinstalling.

Then open **tidal-dl-ng**, click **Login** and follow the device-login link. The first time a
command runs, upbeat-web points tidal-dl-ng's `download_base_path` at the inbox, sets
`quality_audio` to `HI_RES_LOSSLESS` (the stock `HIGH` setting downloads AAC `.m4a`, which
can't be uploaded) and fills in `path_binary_ffmpeg`. tidal-dl-ng does not look for ffmpeg on
`PATH`; without that setting it leaves lossless audio inside `.m4a` files instead of extracting
the FLAC. Only unset or default values are changed; your own choices are kept.

### Inbox layout

Releases are found at any depth (up to 4 levels), so tidal-dl-ng's
`Albums/<Artist> - <Album>/` layout works as-is. A folder is a release when it holds
audio itself or through disc folders (`CD1`, `Disc 2`, `Vol. 3`, …). Everything inside a
release, including disc folders, is handled by tagging, spectrograms, verify, transcodes
(which keep the folder layout) and torrents. Renaming a release keeps it in the same parent folder.

## Automatic builds

`.github/workflows/docker.yml` builds the image on every push to `main` and pushes it to
`ghcr.io/<owner>/upbeat-web` with the tags `latest`, `sha-…` and semver for `v*` tags.
Pull requests are built but not pushed. `.github/workflows/ci.yml` runs the tests and type-checks the WASM front-end.

## Development

Requirements: Rust stable, the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` matching the
version in `Cargo.lock`, and `sox`, `flac` and `ffmpeg` on your PATH.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
./scripts/build-web.sh debug          # compiles the Leptos app into ./dist
UPBEAT_DATA_DIR=./data UPBEAT_INBOX_DIR=~/music/inbox UPBEAT_OUTPUT_DIR=~/music/out \
  cargo run -p upbeat-web             # http://localhost:8080
cargo test -p upbeat-web
```

The front-end in `dist/` is embedded into the server binary at compile time, so rebuild the server after
rebuilding the web app.

### Layout

```
crates/common   shared API types (settings, releases, jobs, events, …)
crates/server   axum server
  api.rs        REST + SSE (/api/events) + WebSocket (/api/tidal/ws)
  jobs.rs       async job manager: queue, concurrency, cancellation, persisted logs
  library.rs    release scan & analysis, checks, local BBCode description, naming
  tags.rs       tag reading/editing (lofty) + flacmeta.rs, a safe FLAC metadata writer
  audio.rs      spectrograms, flac verification, transcodes (parallel per track)
  torrent.rs    native private .torrent creation (replaces imdl)
  pipeline.rs   the process-and-upload pipeline (upbeat's main loop)
  remote.rs     the ONLY network code: PTPImg, ImgBB, hi-res cover lookup, OPS/RED
  tidal.rs      tidal-dl-ng in a pseudo-terminal
  db.rs         SQLite (settings, jobs, logs, uploads)
crates/web      Leptos CSR front-end (dashboard, library, release, jobs, uploads, tidal, settings)
```

### Environment variables

| Variable | Default | |
|---|---|---|
| `UPBEAT_BIND` | `0.0.0.0:8080` | listen address |
| `UPBEAT_DATA_DIR` | `./data` (`/data` in Docker) | database & caches |
| `UPBEAT_INBOX_DIR` / `UPBEAT_OUTPUT_DIR` / `UPBEAT_WATCH_DIR` | `/music/inbox`, `/music/output`, – | seed values on first start only |
| `UPBEAT_TIDAL_DIR`, `UPBEAT_TIDAL_PIP_SPEC` | inbox, `tidal-dl-ng` | seed values on first start only |
| `RUST_LOG` | `info` | log level |

## Differences from upbeat

* No interactive prompts. Release type, tracker, image host and which versions to create or upload are all chosen in the
  upload form. Every field sent to the tracker can be edited first.
* The description comes from local data. The MusicBrainz link uses the `MUSICBRAINZ_ALBUMID` tag, and streaming
  links come from URL tags when the files have them. MusicBrainz is no longer required.
* 16-bit transcodes keep the sample-rate family (96 kHz → 48 kHz, 88.2 kHz → 44.1 kHz) rather than always resampling to
  44.1 kHz, and tags are copied across explicitly.
* Torrents are created natively instead of with `imdl`. They are stored in `/data/torrents` and copied to the output
  folder (and the optional watch folder).
* upbeat's unfinished `--fill-missing` stub (it fetched a hard-coded user's torrent page) was not ported, because it would
  contact the trackers outside an upload.
