//! Minimal, safe FLAC metadata writer for Vorbis comments and pictures.
//!
//! Audio frames are never touched: if the new metadata fits into the space
//! of the old metadata (using PADDING), it is rewritten in place; otherwise
//! the file is rebuilt into a temporary file and atomically renamed.

use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};

const STREAMINFO: u8 = 0;
const PADDING: u8 = 1;
const VORBIS_COMMENT: u8 = 4;
const PICTURE: u8 = 6;
const DEFAULT_PADDING: usize = 8192;
const MAX_BLOCK: usize = 0xFF_FFFF;

pub struct FlacMeta {
    blocks: Vec<(u8, Vec<u8>)>,
    audio_offset: u64,
}

pub fn read(path: &Path) -> Result<FlacMeta> {
    let mut f = BufReader::new(File::open(path)?);
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)?;
    if &magic != b"fLaC" {
        bail!("{} is not a FLAC file (ID3-prefixed FLAC is not supported)", path.display());
    }
    let mut blocks = Vec::new();
    let mut offset = 4u64;
    loop {
        let mut h = [0u8; 4];
        f.read_exact(&mut h)?;
        let last = h[0] & 0x80 != 0;
        let ty = h[0] & 0x7F;
        let len = u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize;
        let mut body = vec![0u8; len];
        f.read_exact(&mut body)?;
        offset += 4 + len as u64;
        blocks.push((ty, body));
        if last {
            break;
        }
    }
    if blocks.first().map(|b| b.0) != Some(STREAMINFO) {
        bail!("malformed FLAC: STREAMINFO is not the first block");
    }
    Ok(FlacMeta { blocks, audio_offset: offset })
}

impl FlacMeta {
    /// Existing Vorbis comments in file order.
    pub fn comments(&self) -> Vec<(String, String)> {
        let Some((_, b)) = self.blocks.iter().find(|b| b.0 == VORBIS_COMMENT) else { return vec![] };
        let rd = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
        let mut out = Vec::new();
        let Some(vlen) = rd(0) else { return out };
        let mut o = 4 + vlen as usize;
        let Some(count) = rd(o) else { return out };
        o += 4;
        for _ in 0..count {
            let Some(len) = rd(o) else { break };
            o += 4;
            let Some(raw) = b.get(o..o + len as usize) else { break };
            o += len as usize;
            let s = String::from_utf8_lossy(raw);
            if let Some((k, v)) = s.split_once('=') {
                out.push((k.to_uppercase(), v.to_string()));
            }
        }
        out
    }

    pub fn vendor(&self) -> String {
        self.blocks
            .iter()
            .find(|b| b.0 == VORBIS_COMMENT)
            .and_then(|(_, body)| {
                let len = u32::from_le_bytes(body.get(0..4)?.try_into().ok()?) as usize;
                body.get(4..4 + len).map(|v| String::from_utf8_lossy(v).to_string())
            })
            .unwrap_or_else(|| "upbeat-web".into())
    }
}

fn vorbis_block(vendor: &str, comments: &[(String, String)]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    b.extend_from_slice(vendor.as_bytes());
    b.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for (k, v) in comments {
        let entry = format!("{k}={v}");
        b.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        b.extend_from_slice(entry.as_bytes());
    }
    b
}

fn encode(blocks: &[(u8, Vec<u8>)], padding: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut all: Vec<(u8, &[u8])> = blocks.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    let pad = vec![0u8; padding];
    all.push((PADDING, &pad));
    let n = all.len();
    for (i, (ty, body)) in all.into_iter().enumerate() {
        if body.len() > MAX_BLOCK {
            bail!("metadata block too large");
        }
        let last = if i == n - 1 { 0x80 } else { 0 };
        out.push(last | ty);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(body);
    }
    Ok(out)
}

/// Replace the Vorbis comments (and optionally drop all pictures) of a FLAC file.
pub fn write(path: &Path, comments: &[(String, String)], remove_pictures: bool) -> Result<()> {
    let meta = read(path)?;
    let vendor = meta.vendor();
    let vc = vorbis_block(&vendor, comments);

    let mut blocks: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut inserted = false;
    for (ty, body) in meta.blocks.iter() {
        match *ty {
            PADDING => {}
            VORBIS_COMMENT => {
                if !inserted {
                    blocks.push((VORBIS_COMMENT, vc.clone()));
                    inserted = true;
                }
            }
            PICTURE if remove_pictures => {}
            t => blocks.push((t, body.clone())),
        }
        if *ty == STREAMINFO && !meta.blocks.iter().any(|b| b.0 == VORBIS_COMMENT) {
            blocks.push((VORBIS_COMMENT, vc.clone()));
            inserted = true;
        }
    }

    let used: usize = blocks.iter().map(|(_, b)| 4 + b.len()).sum();
    let available = (meta.audio_offset - 4) as usize;
    if used + 4 <= available {
        // Fits: rewrite metadata in place, keep the same audio offset.
        let bytes = encode(&blocks, available - used - 4)?;
        debug_assert_eq!(bytes.len(), available);
        let mut f = OpenOptions::new().write(true).open(path)?;
        f.seek(SeekFrom::Start(4))?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        return Ok(());
    }

    // Rebuild the file.
    let bytes = encode(&blocks, DEFAULT_PADDING)?;
    let tmp = path.with_file_name(format!(".{}.upbeat-tmp", path.file_name().unwrap().to_string_lossy()));
    {
        let mut src = File::open(path)?;
        src.seek(SeekFrom::Start(meta.audio_offset))?;
        let mut out = BufWriter::new(File::create(&tmp)?);
        out.write_all(b"fLaC")?;
        out.write_all(&bytes)?;
        std::io::copy(&mut src, &mut out).context("copying audio frames")?;
        out.flush()?;
        out.get_ref().sync_all()?;
    }
    if let Ok(m) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}
