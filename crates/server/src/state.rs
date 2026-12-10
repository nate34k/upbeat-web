//! Shared application state.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use common::{Event, Settings};
use tokio::sync::broadcast;

use crate::db::Db;
use crate::jobs::Jobs;
use crate::library::Library;
use crate::tidal::Tidal;

pub struct AppState {
    pub db: Db,
    pub settings: RwLock<Settings>,
    pub jobs: Jobs,
    pub events: broadcast::Sender<Event>,
    pub library: Library,
    pub tidal: Tidal,
    pub data_dir: PathBuf,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn spectrogram_cache(&self) -> PathBuf {
        self.data_dir.join("spectrograms")
    }
}
