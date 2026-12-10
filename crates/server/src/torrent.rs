//! Native private .torrent creation (replaces the external `imdl` binary).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use sha1::{Digest, Sha1};

pub enum Bencode {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Bencode>),
    Dict(BTreeMap<Vec<u8>, Bencode>),
}

impl Bencode {
    pub fn str(s: &str) -> Bencode {
        Bencode::Bytes(s.as_bytes().to_vec())
    }
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Bencode::Int(i) => out.extend_from_slice(format!("i{i}e").as_bytes()),
            Bencode::Bytes(b) => {
                out.extend_from_slice(format!("{}:", b.len()).as_bytes());
                out.extend_from_slice(b);
            }
            Bencode::List(l) => {
                out.push(b'l');
                for x in l {
                    x.encode(out);
                }
                out.push(b'e');
            }
            Bencode::Dict(d) => {
                out.push(b'd');
                for (k, v) in d {
                    Bencode::Bytes(k.clone()).encode(out);
                    v.encode(out);
                }
                out.push(b'e');
            }
        }
    }
}

fn dict(items: Vec<(&str, Bencode)>) -> Bencode {
    Bencode::Dict(items.into_iter().map(|(k, v)| (k.as_bytes().to_vec(), v)).collect())
}

/// Pick a piece size so the torrent has roughly 1000–2000 pieces (32 KiB – 16 MiB).
pub fn piece_length(total: u64) -> u64 {
    let mut pl: u64 = 32 * 1024;
    while total / pl > 1500 && pl < 16 * 1024 * 1024 {
        pl *= 2;
    }
    pl
}

fn collect_files(root: &Path) -> Result<Vec<(PathBuf, Vec<String>, u64)>> {
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(root).sort_by_file_name() {
        let e = e?;
        if !e.file_type().is_file() {
            continue;
        }
        let rel = e.path().strip_prefix(root)?;
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
        if parts.iter().any(|p| p.starts_with('.')) {
            continue;
        }
        out.push((e.path().to_path_buf(), parts, e.metadata()?.len()));
    }
    Ok(out)
}

/// Create a private multi-file torrent for `dir`. Blocking — call from spawn_blocking.
pub fn create(dir: &Path, announce: &str, source: &str, out: &Path, progress: impl Fn(f32)) -> Result<()> {
    let files = collect_files(dir)?;
    if files.is_empty() {
        bail!("no files to add to torrent");
    }
    let total: u64 = files.iter().map(|f| f.2).sum();
    let pl = piece_length(total);
    let mut pieces = Vec::new();
    let mut hasher = Sha1::new();
    let mut in_piece = 0u64;
    let mut done = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    for (path, _, _) in &files {
        let mut f = std::fs::File::open(path)?;
        loop {
            let want = ((pl - in_piece) as usize).min(buf.len());
            let n = f.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            in_piece += n as u64;
            done += n as u64;
            if in_piece == pl {
                pieces.extend_from_slice(&hasher.finalize_reset());
                in_piece = 0;
                if (pieces.len() / 20) % 64 == 0 {
                    progress(done as f32 / total as f32);
                }
            }
        }
    }
    if in_piece > 0 {
        pieces.extend_from_slice(&hasher.finalize_reset());
    }

    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let file_list = files
        .iter()
        .map(|(_, parts, len)| {
            dict(vec![
                ("length", Bencode::Int(*len as i64)),
                ("path", Bencode::List(parts.iter().map(|p| Bencode::str(p)).collect())),
            ])
        })
        .collect();
    let info = dict(vec![
        ("files", Bencode::List(file_list)),
        ("name", Bencode::str(&name)),
        ("piece length", Bencode::Int(pl as i64)),
        ("pieces", Bencode::Bytes(pieces)),
        ("private", Bencode::Int(1)),
        ("source", Bencode::str(source)),
    ]);
    let root = dict(vec![
        ("announce", Bencode::str(announce)),
        ("created by", Bencode::str(concat!("upbeat-web/", env!("CARGO_PKG_VERSION")))),
        ("creation date", Bencode::Int(chrono::Utc::now().timestamp())),
        ("info", info),
    ]);
    let mut bytes = Vec::new();
    root.encode(&mut bytes);
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(out, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bencode() {
        let mut v = Vec::new();
        dict(vec![("b", Bencode::Int(1)), ("a", Bencode::str("x"))]).encode(&mut v);
        assert_eq!(v, b"d1:a1:x1:bi1ee");
        assert_eq!(piece_length(100 * 1024 * 1024), 128 * 1024);
    }
}
