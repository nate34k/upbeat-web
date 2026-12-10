//! Local metadata reading and Picard-style tag editing (FLAC Vorbis comments
//! and MP3 ID3v2). Nothing here touches the network.

use std::fs::File;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use common::{PictureInfo, TagEntry, TagOp, TrackInfo};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::ogg::OggPictureStorage;
use lofty::picture::Picture;
use lofty::prelude::{ItemKey, TagExt};
use lofty::tag::{ItemValue, Tag, TagItem, TagType};

pub const AUDIO_EXTS: [&str; 2] = ["flac", "mp3"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn is_flac(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("flac")).unwrap_or(false)
}

fn group(items: impl Iterator<Item = (String, String)>) -> Vec<TagEntry> {
    let mut out: Vec<TagEntry> = Vec::new();
    for (k, v) in items {
        let k = k.to_uppercase();
        match out.iter_mut().find(|e| e.key == k) {
            Some(e) => e.values.push(v),
            None => out.push(TagEntry { key: k, values: vec![v] }),
        }
    }
    out
}

fn picture_info(p: &Picture) -> PictureInfo {
    PictureInfo {
        kind: format!("{:?}", p.pic_type()),
        mime: p.mime_type().map(|m| m.as_str().to_string()).unwrap_or_default(),
        size: p.data().len(),
        description: p.description().unwrap_or_default().to_string(),
    }
}

fn first_num(tags: &[TagEntry], key: &str) -> Option<u32> {
    tags.iter()
        .find(|t| t.key == key)
        .and_then(|t| t.values.first())
        .and_then(|v| v.split('/').next())
        .and_then(|v| v.trim().parse().ok())
}

pub fn first_value(tags: &[TagEntry], key: &str) -> Option<String> {
    tags.iter()
        .find(|t| t.key == key)
        .and_then(|t| t.values.first())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn read_flac(path: &Path) -> Result<(Vec<TagEntry>, Vec<PictureInfo>, Props)> {
    let mut f = File::open(path)?;
    let flac = FlacFile::read_from(&mut f, ParseOptions::new())?;
    let p = flac.properties();
    let props = Props {
        duration: p.duration().as_secs_f64(),
        bit_depth: Some(p.bit_depth()),
        sample_rate: Some(p.sample_rate()),
        channels: Some(p.channels()),
        bitrate: Some(p.audio_bitrate()),
    };
    let mut tags = Vec::new();
    let mut pics: Vec<PictureInfo> = flac.pictures().iter().map(|(p, _)| picture_info(p)).collect();
    if let Some(vc) = flac.vorbis_comments() {
        tags = group(vc.items().map(|(k, v)| (k.to_string(), v.to_string())));
        pics.extend(vc.pictures().iter().map(|(p, _)| picture_info(p)));
    }
    Ok((tags, pics, props))
}

struct Props {
    duration: f64,
    bit_depth: Option<u8>,
    sample_rate: Option<u32>,
    channels: Option<u8>,
    bitrate: Option<u32>,
}

fn item_key_name(key: &ItemKey) -> Option<String> {
    key.map_key(TagType::VorbisComments, true).map(|s| s.to_string()).or_else(|| match key {
        ItemKey::Unknown(s) => Some(s.clone()),
        _ => None,
    })
}

fn read_generic(path: &Path) -> Result<(Vec<TagEntry>, Vec<PictureInfo>, Props)> {
    let tf = lofty::read_from_path(path)?;
    let p = tf.properties();
    let props = Props {
        duration: p.duration().as_secs_f64(),
        bit_depth: p.bit_depth(),
        sample_rate: p.sample_rate(),
        channels: p.channels(),
        bitrate: p.audio_bitrate(),
    };
    let mut tags = Vec::new();
    let mut pics = Vec::new();
    if let Some(tag) = tf.primary_tag().or_else(|| tf.first_tag()) {
        tags = group(tag.items().filter_map(|it| {
            let k = item_key_name(it.key())?;
            let v = match it.value() {
                ItemValue::Text(t) | ItemValue::Locator(t) => t.clone(),
                ItemValue::Binary(_) => return None,
            };
            Some((k, v))
        }));
        pics = tag.pictures().iter().map(picture_info).collect();
    }
    Ok((tags, pics, props))
}

pub fn read_track(path: &Path) -> Result<TrackInfo> {
    let (tags, pictures, props) = if is_flac(path) { read_flac(path) } else { read_generic(path) }
        .with_context(|| format!("reading tags from {}", path.display()))?;
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file_name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    Ok(TrackInfo {
        disc: first_num(&tags, "DISCNUMBER"),
        track: first_num(&tags, "TRACKNUMBER"),
        title: first_value(&tags, "TITLE").unwrap_or_else(|| file_name.clone()),
        artist: first_value(&tags, "ARTIST").unwrap_or_default(),
        duration_secs: props.duration,
        bit_depth: props.bit_depth,
        sample_rate: props.sample_rate,
        channels: props.channels,
        bitrate_kbps: props.bitrate,
        size_bytes: size,
        format: path.extension().and_then(|e| e.to_str()).unwrap_or("").to_uppercase(),
        file_name,
        tags,
        pictures,
    })
}

fn valid_key(key: &str) -> Result<String> {
    let k = key.trim().to_uppercase();
    if k.is_empty() || k.chars().any(|c| !(' '..='}').contains(&c) || c == '=') {
        return Err(anyhow!("invalid tag name {key:?}"));
    }
    Ok(k)
}

fn apply_vorbis(items: &mut Vec<(String, String)>, ops: &[TagOp]) -> Result<bool> {
    // Ordered list so edited tags keep their position (like Picard).
    let mut remove_pics = false;
    for op in ops {
        match op {
            TagOp::Set { key, values } => {
                let k = valid_key(key)?;
                let pos = items.iter().position(|(ik, _)| *ik == k).unwrap_or(items.len());
                let before = items[..pos].iter().filter(|(ik, _)| *ik != k).count();
                items.retain(|(ik, _)| *ik != k);
                let at = before.min(items.len());
                let new: Vec<(String, String)> =
                    values.iter().filter(|v| !v.is_empty()).map(|v| (k.clone(), v.clone())).collect();
                items.splice(at..at, new);
            }
            TagOp::Remove { key } => {
                let k = valid_key(key)?;
                items.retain(|(ik, _)| *ik != k);
            }
            TagOp::Rename { from, to } => {
                let (from, to) = (valid_key(from)?, valid_key(to)?);
                for (ik, _) in items.iter_mut() {
                    if *ik == from {
                        *ik = to.clone();
                    }
                }
            }
            TagOp::RemovePictures => {
                remove_pics = true;
                items.retain(|(k, _)| k != "METADATA_BLOCK_PICTURE" && k != "COVERART");
            }
        }
    }
    Ok(remove_pics)
}

fn apply_generic(tag: &mut Tag, ops: &[TagOp]) -> Result<bool> {
    let mut remove_pics = false;
    let key_of = |k: &str| -> Result<ItemKey> {
        let k = valid_key(k)?;
        Ok(ItemKey::from_key(TagType::VorbisComments, &k))
    };
    for op in ops {
        match op {
            TagOp::Set { key, values } => {
                let ik = key_of(key)?;
                tag.remove_key(&ik);
                for v in values.iter().filter(|v| !v.is_empty()) {
                    tag.push_unchecked(TagItem::new(ik.clone(), ItemValue::Text(v.clone())));
                }
            }
            TagOp::Remove { key } => tag.remove_key(&key_of(key)?),
            TagOp::Rename { from, to } => {
                let from = key_of(from)?;
                let to = key_of(to)?;
                let vals: Vec<String> = tag.take_strings(&from).collect();
                for v in vals {
                    tag.push_unchecked(TagItem::new(to.clone(), ItemValue::Text(v)));
                }
            }
            TagOp::RemovePictures => remove_pics = true,
        }
    }
    Ok(remove_pics)
}

/// Apply tag operations to a single file and save it.
pub fn write_track(path: &Path, ops: &[TagOp]) -> Result<()> {
    if is_flac(path) {
        // lofty 0.22 can corrupt FLAC files without a trailing PADDING block,
        // so FLAC metadata is written by our own small writer.
        let meta = crate::flacmeta::read(path)?;
        let mut items = meta.comments();
        let remove_pics = apply_vorbis(&mut items, ops)?;
        crate::flacmeta::write(path, &items, remove_pics).with_context(|| format!("saving {}", path.display()))?;
    } else {
        let mut tf = lofty::read_from_path(path)?;
        let tag_type = tf.primary_tag_type();
        if tf.tag(tag_type).is_none() {
            tf.insert_tag(Tag::new(tag_type));
        }
        let tag = tf.tag_mut(tag_type).ok_or_else(|| anyhow!("no tag"))?;
        let remove_pics = apply_generic(tag, ops)?;
        if remove_pics {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
        }
        tag.save_to_path(path, WriteOptions::default())
            .with_context(|| format!("saving {}", path.display()))?;
    }
    Ok(())
}

/// Copy all text tags from one file onto another (used after transcoding).
pub fn copy_tags(from: &Path, to: &Path) -> Result<()> {
    let src = read_track(from)?;
    let mut ops: Vec<TagOp> = Vec::new();
    let dst = read_track(to)?;
    for t in dst.tags {
        ops.push(TagOp::Remove { key: t.key });
    }
    for t in src.tags {
        ops.push(TagOp::Set { key: t.key, values: t.values });
    }
    write_track(to, &ops)
}

/// Extract the first embedded picture of a file.
pub fn embedded_picture(path: &Path) -> Result<Option<(Vec<u8>, String)>> {
    if is_flac(path) {
        let mut f = File::open(path)?;
        let flac = FlacFile::read_from(&mut f, ParseOptions::new())?;
        let pic = flac
            .pictures()
            .first()
            .map(|(p, _)| p.clone())
            .or_else(|| flac.vorbis_comments().and_then(|v| v.pictures().first().map(|(p, _)| p.clone())));
        Ok(pic.map(|p| (p.data().to_vec(), p.mime_type().map(|m| m.as_str().to_string()).unwrap_or("image/jpeg".into()))))
    } else {
        let tf = lofty::read_from_path(path)?;
        Ok(tf
            .primary_tag()
            .and_then(|t| t.pictures().first())
            .map(|p| (p.data().to_vec(), p.mime_type().map(|m| m.as_str().to_string()).unwrap_or("image/jpeg".into()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flac_roundtrip_keeps_audio_valid() {
        let dir = std::env::temp_dir().join(format!("upbeat-tagtest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("t.flac");
        let ok = std::process::Command::new("sox")
            .args(["-n", "-r", "48000", "-b", "24", "-c", "2"])
            .arg(&f)
            .args(["synth", "3", "sine", "300"])
            .status();
        if !matches!(ok, Ok(s) if s.success()) {
            eprintln!("sox not available, skipping");
            return;
        }
        for round in 0..3 {
            write_track(
                &f,
                &[
                    TagOp::Set { key: "TITLE".into(), values: vec![format!("A much longer title {round} ").repeat(20)] },
                    TagOp::Set { key: "COMMENT".into(), values: vec!["x".into(), "y".into()] },
                ],
            )
            .unwrap();
            let st = std::process::Command::new("flac").args(["-t", "-s"]).arg(&f).status().unwrap();
            assert!(st.success(), "flac -t failed after round {round}");
        }
        write_track(&f, &[TagOp::Set { key: "TITLE".into(), values: vec!["short".into()] }]).unwrap();
        let st = std::process::Command::new("flac").args(["-t", "-s"]).arg(&f).status().unwrap();
        assert!(st.success(), "flac -t failed after shrinking");
        let t = read_track(&f).unwrap();
        assert_eq!(first_value(&t.tags, "TITLE").as_deref(), Some("short"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
