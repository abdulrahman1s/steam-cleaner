use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use prost::Message;

const PROTOBUF_PAYLOAD_MAGIC: u32 = 0x71F6_17D0;
const PROTOBUF_METADATA_MAGIC: u32 = 0x1F48_12BE;
const PROTOBUF_SIGNATURE_MAGIC: u32 = 0x1B81_B817;
const PROTOBUF_ENDOFMANIFEST_MAGIC: u32 = 0x32C4_15AB;

#[derive(Debug)]
pub struct AllowList {
    pub files: BTreeMap<String, u64>,
    pub warnings: Vec<String>,
}

pub fn load_allow_list(paths: &[PathBuf]) -> Result<AllowList> {
    let mut files = BTreeMap::<String, u64>::new();
    let mut warnings = Vec::new();

    for path in paths {
        match load_manifest(path) {
            Ok(entries) => {
                for entry in entries {
                    files
                        .entry(entry.path)
                        .and_modify(|size| *size = (*size).max(entry.size))
                        .or_insert(entry.size);
                }
            }
            Err(error) => warnings.push(format!("{}: {error:#}", path.display())),
        }
    }

    if files.is_empty() && !warnings.is_empty() {
        bail!("none of the provided manifests contained usable plaintext filenames");
    }

    Ok(AllowList { files, warnings })
}

pub fn normalize_manifest_path(raw: &str) -> Result<String> {
    let replaced = raw.trim().replace('\\', "/");
    if replaced.is_empty() {
        bail!("path is empty");
    }
    if replaced.starts_with('/') || replaced.starts_with('~') {
        bail!("absolute paths are not allowed");
    }
    if replaced.as_bytes().get(1) == Some(&b':') {
        bail!("drive-prefixed paths are not allowed");
    }
    if replaced.contains('\0') {
        bail!("path contains a NUL byte");
    }

    let mut parts = Vec::new();
    for part in replaced.split('/') {
        match part {
            "" | "." => {}
            ".." => bail!("parent-directory components are not allowed"),
            part => parts.push(part),
        }
    }

    if parts.is_empty() {
        bail!("path has no normal components");
    }

    let path = parts.join("/");
    #[cfg(windows)]
    let path = path.to_lowercase();

    Ok(path)
}

#[derive(Debug)]
struct ManifestEntry {
    path: String,
    size: u64,
}

fn load_manifest(path: &Path) -> Result<Vec<ManifestEntry>> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    if bytes.len() >= 4 {
        let magic = u32::from_le_bytes(bytes[0..4].try_into().expect("slice length checked"));
        if matches!(
            magic,
            PROTOBUF_PAYLOAD_MAGIC
                | PROTOBUF_METADATA_MAGIC
                | PROTOBUF_SIGNATURE_MAGIC
                | PROTOBUF_ENDOFMANIFEST_MAGIC
        ) {
            return parse_steam_manifest(&bytes);
        }
    }

    parse_plaintext_manifest(&bytes)
}

fn parse_plaintext_manifest(bytes: &[u8]) -> Result<Vec<ManifestEntry>> {
    let text =
        std::str::from_utf8(bytes).context("manifest is neither Steam protobuf nor UTF-8")?;
    let mut entries = Vec::new();

    for (line_number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let path = if let Some((maybe_size, rest)) = line.split_once(char::is_whitespace) {
            if maybe_size.parse::<u64>().is_ok() {
                rest.trim()
            } else {
                line
            }
        } else {
            line
        };

        let path = normalize_manifest_path(path)
            .with_context(|| format!("invalid path on line {}", line_number + 1))?;
        entries.push(ManifestEntry { path, size: 0 });
    }

    Ok(entries)
}

fn parse_steam_manifest(bytes: &[u8]) -> Result<Vec<ManifestEntry>> {
    let mut cursor = Cursor::new(bytes);
    let mut payload = None;
    let mut metadata = None;

    loop {
        let magic = cursor
            .read_u32()
            .context("manifest ended before section magic")?;
        if magic == PROTOBUF_ENDOFMANIFEST_MAGIC {
            break;
        }

        let length = cursor
            .read_u32()
            .with_context(|| format!("manifest section {magic:#x} is missing its length"))?
            as usize;
        let section = cursor
            .read_bytes(length)
            .with_context(|| format!("manifest section {magic:#x} is truncated"))?;

        match magic {
            PROTOBUF_PAYLOAD_MAGIC => {
                payload = Some(
                    ContentManifestPayload::decode(section)
                        .context("failed to decode manifest payload")?,
                );
            }
            PROTOBUF_METADATA_MAGIC => {
                metadata = Some(
                    ContentManifestMetadata::decode(section)
                        .context("failed to decode manifest metadata")?,
                );
            }
            PROTOBUF_SIGNATURE_MAGIC => {}
            _ => bail!("unsupported depot manifest magic {magic:#x}"),
        }
    }

    let payload = payload.context("manifest is missing payload section")?;
    let metadata = metadata.context("manifest is missing metadata section")?;
    if metadata.filenames_encrypted {
        bail!("manifest filenames are encrypted; a decrypted manifest or plaintext path list is required");
    }

    let mut entries = Vec::with_capacity(payload.mappings.len());
    for mapping in payload.mappings {
        let path = normalize_manifest_path(&mapping.filename)
            .with_context(|| format!("invalid manifest path {:?}", mapping.filename))?;
        entries.push(ManifestEntry {
            path,
            size: mapping.size,
        });
    }

    Ok(entries)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn read_u32(&mut self) -> Result<u32> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_le_bytes(
            bytes.try_into().expect("slice length checked"),
        ))
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(len)
            .context("manifest offset overflow")?;
        if end > self.bytes.len() {
            bail!("unexpected end of manifest");
        }
        let bytes = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(bytes)
    }
}

#[derive(Clone, PartialEq, Message)]
struct ContentManifestPayload {
    #[prost(message, repeated, tag = "1")]
    mappings: Vec<FileMapping>,
}

#[derive(Clone, PartialEq, Message)]
struct FileMapping {
    #[prost(string, tag = "1")]
    filename: String,
    #[prost(uint64, tag = "2")]
    size: u64,
    #[prost(uint32, tag = "3")]
    flags: u32,
    #[prost(bytes, tag = "4")]
    sha_filename: Vec<u8>,
    #[prost(bytes, tag = "5")]
    sha_content: Vec<u8>,
    #[prost(message, repeated, tag = "6")]
    chunks: Vec<ChunkData>,
    #[prost(string, tag = "7")]
    linktarget: String,
}

#[derive(Clone, PartialEq, Message)]
struct ChunkData {
    #[prost(bytes, tag = "1")]
    sha: Vec<u8>,
    #[prost(fixed32, tag = "2")]
    crc: u32,
    #[prost(uint64, tag = "3")]
    offset: u64,
    #[prost(uint32, tag = "4")]
    cb_original: u32,
    #[prost(uint32, tag = "5")]
    cb_compressed: u32,
}

#[derive(Clone, PartialEq, Message)]
struct ContentManifestMetadata {
    #[prost(uint32, tag = "1")]
    depot_id: u32,
    #[prost(uint64, tag = "2")]
    gid_manifest: u64,
    #[prost(uint32, tag = "3")]
    creation_time: u32,
    #[prost(bool, tag = "4")]
    filenames_encrypted: bool,
    #[prost(uint64, tag = "5")]
    cb_disk_original: u64,
    #[prost(uint64, tag = "6")]
    cb_disk_compressed: u64,
    #[prost(uint32, tag = "7")]
    unique_chunks: u32,
    #[prost(uint32, tag = "8")]
    crc_encrypted: u32,
    #[prost(uint32, tag = "9")]
    crc_clear: u32,
}

#[cfg(test)]
mod tests {
    use prost::Message;

    use super::{
        normalize_manifest_path, parse_steam_manifest, ContentManifestMetadata,
        ContentManifestPayload, FileMapping, PROTOBUF_ENDOFMANIFEST_MAGIC, PROTOBUF_METADATA_MAGIC,
        PROTOBUF_PAYLOAD_MAGIC, PROTOBUF_SIGNATURE_MAGIC,
    };

    #[test]
    fn normalizes_manifest_paths() {
        assert_eq!(
            normalize_manifest_path(r#"bin\game.exe"#).unwrap(),
            "bin/game.exe"
        );
        assert!(normalize_manifest_path("../outside").is_err());
        assert!(normalize_manifest_path("/outside").is_err());
    }

    #[test]
    fn parses_protobuf_depot_manifest() {
        let payload = ContentManifestPayload {
            mappings: vec![FileMapping {
                filename: r#"bin\game.exe"#.to_owned(),
                size: 42,
                flags: 0,
                sha_filename: Vec::new(),
                sha_content: Vec::new(),
                chunks: Vec::new(),
                linktarget: String::new(),
            }],
        };
        let metadata = ContentManifestMetadata {
            depot_id: 1,
            gid_manifest: 2,
            creation_time: 3,
            filenames_encrypted: false,
            cb_disk_original: 42,
            cb_disk_compressed: 24,
            unique_chunks: 1,
            crc_encrypted: 0,
            crc_clear: 0,
        };

        let mut bytes = Vec::new();
        push_section(&mut bytes, PROTOBUF_PAYLOAD_MAGIC, payload.encode_to_vec());
        push_section(
            &mut bytes,
            PROTOBUF_METADATA_MAGIC,
            metadata.encode_to_vec(),
        );
        push_section(&mut bytes, PROTOBUF_SIGNATURE_MAGIC, Vec::new());
        bytes.extend(PROTOBUF_ENDOFMANIFEST_MAGIC.to_le_bytes());

        let entries = parse_steam_manifest(&bytes).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "bin/game.exe");
        assert_eq!(entries[0].size, 42);
    }

    fn push_section(bytes: &mut Vec<u8>, magic: u32, payload: Vec<u8>) {
        bytes.extend(magic.to_le_bytes());
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
    }
}
