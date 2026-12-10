//! upbeat-web — a self-hosted web version of upbeat.

mod api;
mod assets;
mod audio;
mod db;
mod flacmeta;
mod genre;
mod jobs;
mod library;
mod pipeline;
mod remote;
mod state;
mod tags;
mod tidal;
mod torrent;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use common::Settings;
use tower_http::compression::CompressionLayer;
use tracing_subscriber::EnvFilter;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn")))
        .init();

    let data_dir = PathBuf::from(env_or("UPBEAT_DATA_DIR", "./data"));
    std::fs::create_dir_all(&data_dir)?;
    let db = db::Db::open(&data_dir.join("upbeat.db"))?;

    let settings = match db.load_settings()? {
        Some(s) => s,
        None => {
            // First start: seed directories from the environment (Docker volumes).
            let mut s = Settings::default();
            s.inbox_dir = env_or("UPBEAT_INBOX_DIR", &s.inbox_dir);
            s.output_dir = env_or("UPBEAT_OUTPUT_DIR", &s.output_dir);
            s.tidal_download_dir = env_or("UPBEAT_TIDAL_DIR", &s.inbox_dir);
            s.watch_dir = env_or("UPBEAT_WATCH_DIR", "");
            s.tidal_pip_spec = env_or("UPBEAT_TIDAL_PIP_SPEC", &s.tidal_pip_spec);
            db.save_settings(&s)?;
            s
        }
    };
    for d in [&settings.inbox_dir, &settings.output_dir] {
        if let Err(e) = std::fs::create_dir_all(d) {
            tracing::warn!("cannot create {d}: {e}");
        }
    }

    let (events, _) = tokio::sync::broadcast::channel(4096);
    let jobs = jobs::Jobs::new(db.clone(), events.clone(), settings.max_concurrent_jobs);
    let tidal = tidal::Tidal::new(data_dir.clone(), jobs.clone());
    let state = Arc::new(state::AppState {
        db,
        settings: RwLock::new(settings),
        jobs,
        events,
        library: library::Library::default(),
        tidal,
        data_dir,
    });

    let app = api::router(state)
        .fallback(assets::serve)
        .layer(CompressionLayer::new());

    let bind = env_or("UPBEAT_BIND", "0.0.0.0:8080");
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("upbeat-web listening on http://{bind}");
    axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
