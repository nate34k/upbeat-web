pub mod dashboard;
pub mod history;
pub mod jobs;
pub mod library;
pub mod release;
pub mod settings;
pub mod tidal;

pub fn release_storage_get(key: &str) -> Option<String> {
    release::storage().and_then(|s| s.get_item(key).ok().flatten())
}

pub fn release_storage_set(key: &str, value: &str) {
    if let Some(s) = release::storage() {
        let _ = s.set_item(key, value);
    }
}
