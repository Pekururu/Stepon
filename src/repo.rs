//! Stepoff Repository Format v1 (`.stepoff-repo/`) publisher, verifier, auto-config exporter,
//! FastCDC chunker, and Ed25519 manifest signer. See `docs/stepoff-repo-format.md`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use chrono::Utc;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use fastcdc::v2020::StreamCDC;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::config::{
    AddonGroup, Config, LaunchOptions, RepoAuth, RepoConfig, RepoEvent, ServerEntry,
};

pub const SCHEMA: u32 = 1;
pub const META_DIR: &str = ".stepoff-repo";
pub const AUTOCONFIG_FILE: &str = "autoconfig.json";
pub const AUTOCONFIG_EXT: &str = "sorepo";
const STAGING_DIR: &str = ".stepoff-repo.staging";
const PREVIOUS_DIR: &str = ".stepoff-repo.previous";
const CHUNKS_DIR: &str = "chunks";
const CHUNK_MAGIC: [u8; 4] = *b"STCK";
const CHUNK_VERSION: u8 = 1;
const MAX_CHANGELOGS: usize = 200;

pub const CHUNK_MIN: u32 = 128 * 1024;
pub const CHUNK_AVG: u32 = 512 * 1024;
pub const CHUNK_MAX: u32 = 2 * 1024 * 1024;
pub const CHUNK_THRESHOLD: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkParams {
    pub algorithm: String,
    pub level: u8,
    pub min_size: u32,
    pub avg_size: u32,
    pub max_size: u32,
    pub threshold: u64,
}

impl Default for ChunkParams {
    fn default() -> Self {
        Self {
            algorithm: "fastcdc-2020".into(),
            level: 1,
            min_size: CHUNK_MIN,
            avg_size: CHUNK_AVG,
            max_size: CHUNK_MAX,
            threshold: CHUNK_THRESHOLD,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRef {
    pub path: String,
    pub gzip: String,
    pub blake3: String,
    pub gzip_blake3: String,
    pub bytes: u64,
    pub gzip_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub path: String,
    pub blake3: String,
}

/// Full Arma3Sync-style auto-config written to `.stepoff-repo/autoconfig.json`
/// and exportable as a standalone `*.sorepo` file for one-click Stepoff setup.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoConfig {
    pub schema: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<RepoAuth>,
    pub max_connections: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_event: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_local: Vec<String>,
    #[serde(default)]
    pub launch_options: LaunchOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ServerEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepoMeta {
    pub schema: u32,
    pub name: String,
    pub revision: u64,
    pub built_at: String,
    pub total_files: u64,
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    #[serde(default)]
    pub max_connections: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_event: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ServerEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_local: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    pub chunks: ChunkParams,
    pub autoconfig: FileRef,
    pub manifest: ManifestRef,
    pub events: FileRef,
    pub changelogs: FileRef,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub blake3: String,
    pub mtime: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunks_blake3: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub revision: u64,
    pub files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventsDoc {
    pub schema: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_event: String,
    #[serde(default)]
    pub addon_groups: Vec<AddonGroup>,
    #[serde(default)]
    pub events: Vec<RepoEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogEntry {
    pub revision: u64,
    pub built_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default)]
    pub added_mods: Vec<String>,
    #[serde(default)]
    pub updated_mods: Vec<String>,
    #[serde(default)]
    pub removed_mods: Vec<String>,
    pub added_files: usize,
    pub updated_files: usize,
    pub removed_files: usize,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChangelogsDoc {
    pub schema: u32,
    pub entries: Vec<ChangelogEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkRecord {
    pub length: u32,
    pub blake3: [u8; 32],
}

pub enum RepoProgress {
    At(u64, u64),
    Log(String),
}

#[derive(Clone, Debug)]
pub struct Published {
    pub revision: u64,
    pub total_files: usize,
    pub total_bytes: u64,
    pub hashed_files: usize,
    pub reused_files: usize,
    pub chunked_files: usize,
    pub signed: bool,
    /// Nothing differed from the published revision, so it was left as it is.
    pub unchanged: bool,
    pub public_key: Option<String>,
    /// Warnings such as suspected server-only mods found inside a public repository.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CheckReport {
    pub revision: u64,
    pub signed: bool,
    pub signature_ok: Option<bool>,
    pub issues: Vec<String>,
    pub checked_files: usize,
}

impl CheckReport {
    pub fn ok(&self) -> bool {
        self.issues.is_empty() && self.signature_ok != Some(false)
    }
}

/// Snapshot read in the background for the Repositories UI screen.
#[derive(Clone)]
pub struct RepoInfo {
    pub meta: Option<RepoMeta>,
    pub signed: bool,
    pub changelogs: Vec<ChangelogEntry>,
    pub mods: Vec<String>,
    /// Per-mod total bytes from the last published `manifest.json` (used for Events size preview).
    pub mod_sizes: BTreeMap<String, u64>,
    pub error: Option<String>,
}

/// Fast metadata-based pre-publish diff preview (no hashing or writing).
#[derive(Clone, Debug, Default)]
pub struct RepoDiffPreview {
    pub next_revision: u64,
    pub added_mods: Vec<String>,
    pub updated_mods: Vec<String>,
    pub removed_mods: Vec<String>,
    pub added_files: usize,
    pub updated_files: usize,
    pub removed_files: usize,
    pub unchanged_files: usize,
    pub total_files: usize,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
    /// Reasons a publish would be refused.
    pub blockers: Vec<String>,
    /// Groups or events differ from the published ones.
    pub events_changed: bool,
    /// The address, access, servers or launch options differ from the published ones.
    pub settings_changed: bool,
}

impl RepoDiffPreview {
    pub fn has_changes(&self) -> bool {
        self.added_files > 0
            || self.updated_files > 0
            || self.removed_files > 0
            || self.events_changed
            || self.settings_changed
    }
}

// ---------- hex & Ed25519 keys ----------

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode<const N: usize>(text: &str) -> Result<[u8; N], String> {
    let text = text.trim();
    if text.len() != N * 2 {
        return Err(format!(
            "expected {} hex characters, got {}",
            N * 2,
            text.len()
        ));
    }
    let mut out = [0u8; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(format!("invalid hex digit '{}'", byte as char)),
    }
}

/// Generates a new Ed25519 signing key at `path` (and writes the hex public key to `*.pub`).
/// Returns the lowercase 64-char hex public key.
pub fn generate_signing_key(path: &Path) -> Result<String, String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|error| format!("Could not generate key: {error}"))?;
    let key = SigningKey::from_bytes(&seed);
    let pub_hex = hex_encode(key.verifying_key().as_bytes());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    fs::write(path, format!("{}\n", hex_encode(&seed)))
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    let pub_path = path.with_extension("pub");
    fs::write(&pub_path, format!("{pub_hex}\n"))
        .map_err(|error| format!("Could not write {}: {error}", pub_path.display()))?;
    Ok(pub_hex)
}

pub fn load_signing_key(path: &Path) -> Result<SigningKey, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    let seed: [u8; 32] =
        hex_decode(&text).map_err(|error| format!("Invalid Ed25519 key: {error}"))?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn verify_signature(payload: &[u8], sig_hex: &str, pub_hex: &str) -> Result<(), String> {
    let sig_bytes: [u8; 64] =
        hex_decode(sig_hex).map_err(|error| format!("Invalid signature encoding: {error}"))?;
    let pub_bytes: [u8; 32] =
        hex_decode(pub_hex).map_err(|error| format!("Invalid public key encoding: {error}"))?;
    let verifying = VerifyingKey::from_bytes(&pub_bytes)
        .map_err(|error| format!("Invalid Ed25519 public key: {error}"))?;
    let signature = Signature::from_bytes(&sig_bytes);
    verifying
        .verify(payload, &signature)
        .map_err(|_| "Ed25519 signature verification failed".to_owned())
}

// ---------- FastCDC binary chunk index codec ----------

pub fn encode_chunks(chunks: &[ChunkRecord]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + chunks.len() * 36);
    out.extend_from_slice(&CHUNK_MAGIC);
    out.push(CHUNK_VERSION);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    for chunk in chunks {
        out.extend_from_slice(&chunk.length.to_le_bytes());
        out.extend_from_slice(&chunk.blake3);
    }
    out
}

pub fn decode_chunks(bytes: &[u8]) -> Result<Vec<ChunkRecord>, String> {
    if bytes.len() < 12 {
        return Err("chunk index is truncated".into());
    }
    if bytes[0..4] != CHUNK_MAGIC {
        return Err("invalid chunk index magic".into());
    }
    if bytes[4] != CHUNK_VERSION {
        return Err(format!("unsupported chunk index version {}", bytes[4]));
    }
    let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let expected = 12usize
        .checked_add(count.saturating_mul(36))
        .ok_or_else(|| "chunk count overflow".to_owned())?;
    if bytes.len() != expected {
        return Err(format!(
            "chunk index size {} does not match header count {count}",
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(count);
    let (records, _) = bytes[12..].as_chunks::<36>();
    for slice in records {
        let length = u32::from_le_bytes(slice[0..4].try_into().unwrap());
        let blake3: [u8; 32] = slice[4..36].try_into().unwrap();
        out.push(ChunkRecord { length, blake3 });
    }
    Ok(out)
}

/// Computes the full-file BLAKE3 hash and (for files `>= params.threshold`) FastCDC chunks
/// in a single sequential streaming pass.
pub fn hash_and_chunk(
    path: &Path,
    size: u64,
    params: &ChunkParams,
    cancel: &AtomicBool,
    on_bytes: impl Fn(u64),
) -> Result<(String, Option<Vec<ChunkRecord>>), String> {
    let file =
        File::open(path).map_err(|error| format!("Could not open {}: {error}", path.display()))?;
    if size < params.threshold {
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut hasher = blake3::Hasher::new();
        let mut buf = [0u8; 256 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let read = reader
                .read(&mut buf)
                .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            on_bytes(read as u64);
        }
        return Ok((hasher.finalize().to_hex().to_string(), None));
    }

    let chunker = StreamCDC::new(
        file,
        params.min_size as usize,
        params.avg_size as usize,
        params.max_size as usize,
    );
    let mut whole = blake3::Hasher::new();
    let mut chunks = Vec::new();
    for item in chunker {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let chunk = item.map_err(|error| format!("Could not chunk {}: {error}", path.display()))?;
        whole.update(&chunk.data);
        let digest = *blake3::hash(&chunk.data).as_bytes();
        let length = u32::try_from(chunk.length)
            .map_err(|_| format!("Chunk length overflow in {}", path.display()))?;
        chunks.push(ChunkRecord {
            length,
            blake3: digest,
        });
        on_bytes(chunk.length as u64);
    }
    Ok((whole.finalize().to_hex().to_string(), Some(chunks)))
}

// ---------- repository scanning & mod discovery ----------

struct DiskFile {
    rel_posix: String,
    disk_path: PathBuf,
    size: u64,
    mtime: i64,
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

fn walk_repo_files(repo_dir: &Path) -> Result<Vec<DiskFile>, String> {
    if !repo_dir.is_dir() {
        return Err(format!("{} was not found", repo_dir.display()));
    }
    let mut files = Vec::new();
    let walker = WalkDir::new(repo_dir)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_hidden(entry.file_name()));
    for entry in walker {
        let entry = entry.map_err(|error| {
            let broken = error
                .path()
                .filter(|path| path.is_symlink())
                .map(|path| format!("The link {} leads nowhere", path.display()));
            broken.unwrap_or_else(|| format!("Could not walk repo: {error}"))
        })?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(repo_dir)
            .map_err(|error| error.to_string())?;
        let rel_posix = rel
            .components()
            .filter_map(|part| match part {
                std::path::Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if rel_posix.is_empty() {
            continue;
        }
        let meta = fs::metadata(path)
            .map_err(|error| format!("Could not read metadata for {rel_posix}: {error}"))?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |dur| dur.as_secs() as i64);
        files.push(DiskFile {
            rel_posix,
            disk_path: path.to_path_buf(),
            size: meta.len(),
            mtime,
        });
    }
    files.sort_by(|a, b| a.rel_posix.cmp(&b.rel_posix));
    Ok(files)
}

fn looks_like_mod_dir(dir: &Path) -> bool {
    let name = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    if name.starts_with('@') || name.starts_with('!') {
        return true;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let n = entry.file_name().to_string_lossy().to_lowercase();
        n == "addons" || n == "mod.cpp" || n == "meta.cpp"
    })
}

/// Discovers selectable mod entries in a repository for the Events editor
/// (e.g. `@My_Mods`, `Optional_Mods/@HMD`).
pub fn discover_mods(repo_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(repo_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // Follow symlinks via `fs::metadata`.
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if looks_like_mod_dir(&path) {
            found.push(name);
            continue;
        }
        // Container folder (such as Optional_Mods or Modern_Mods): list child mod folders.
        let mut children = Vec::new();
        if let Ok(sub) = fs::read_dir(&path) {
            for child in sub.flatten() {
                let child_name = child.file_name().to_string_lossy().into_owned();
                if child_name.starts_with('.') {
                    continue;
                }
                if fs::metadata(child.path()).is_ok_and(|m| m.is_dir()) {
                    children.push(format!("{name}/{child_name}"));
                }
            }
        }
        if children.is_empty() {
            found.push(name);
        } else {
            found.extend(children);
        }
    }
    found.sort_by_key(|name| name.to_lowercase());
    found
}

/// Groups a POSIX relative file path into its logical mod name for changelogs.
fn mod_bucket(rel_posix: &str) -> String {
    let mut parts = rel_posix.split('/');
    let first = parts.next().unwrap_or_default();
    if first.starts_with('@') || first.starts_with('!') {
        return first.to_owned();
    }
    if let Some(second) = parts.next()
        && second.starts_with('@')
    {
        return format!("{first}/{second}");
    }
    first.to_owned()
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Reads lightweight status for a single repository (used in UI background scan).
pub fn inspect(repo_dir: &Path) -> RepoInfo {
    let meta_dir = repo_dir.join(META_DIR);
    let mods = discover_mods(repo_dir);
    let meta = match read_json::<RepoMeta>(&meta_dir.join("repo.json")) {
        Ok(meta) => meta,
        Err(error) => {
            return RepoInfo {
                meta: None,
                signed: false,
                changelogs: Vec::new(),
                mods,
                mod_sizes: BTreeMap::new(),
                error: Some(error),
            };
        }
    };
    let signed = meta_dir.join("repo.sig").is_file();
    let changelogs = read_json::<ChangelogsDoc>(&meta_dir.join("changelogs.json"))
        .ok()
        .flatten()
        .map(|doc| doc.entries)
        .unwrap_or_default();
    let mut mod_sizes = BTreeMap::new();
    if let Ok(Some(manifest)) = read_json::<Manifest>(&meta_dir.join("manifest.json")) {
        for file in &manifest.files {
            *mod_sizes.entry(mod_bucket(&file.path)).or_insert(0) += file.size;
        }
    }
    RepoInfo {
        meta,
        signed,
        changelogs,
        mods,
        mod_sizes,
        error: None,
    }
}

/// Computes a fast dry-run diff of what `publish()` would change (based on path, size, and mtime)
/// without hashing files or modifying `.stepoff-repo/`.
pub fn preview_diff(config: &Config, repository: &str) -> Result<RepoDiffPreview, String> {
    let repo_dir = config.paths.repos.join(repository);
    let warnings = repo_warnings(config, repository, &repo_dir);
    let blockers = private_entries(config, &repo_dir);
    let disk_files = walk_repo_files(&repo_dir)?;
    let total_bytes: u64 = disk_files.iter().map(|f| f.size).sum();

    let meta_dir = repo_dir.join(META_DIR);
    let prev_meta = read_json::<RepoMeta>(&meta_dir.join("repo.json"))?;
    let prev_manifest = read_json::<Manifest>(&meta_dir.join("manifest.json"))?;
    let prev_files = prev_manifest
        .as_ref()
        .map(|doc| doc.files.as_slice())
        .unwrap_or(&[]);

    let prev_map: HashMap<&str, &ManifestFile> =
        prev_files.iter().map(|f| (f.path.as_str(), f)).collect();
    let disk_map: HashMap<&str, &DiskFile> = disk_files
        .iter()
        .map(|f| (f.rel_posix.as_str(), f))
        .collect();
    let prev_mods: BTreeSet<String> = prev_files.iter().map(|f| mod_bucket(&f.path)).collect();
    let next_mods: BTreeSet<String> = disk_files
        .iter()
        .map(|f| mod_bucket(&f.rel_posix))
        .collect();

    let added_mods: Vec<String> = next_mods.difference(&prev_mods).cloned().collect();
    let removed_mods: Vec<String> = prev_mods.difference(&next_mods).cloned().collect();
    let mut updated_mods_set = BTreeSet::new();
    let (mut added_files, mut updated_files, mut removed_files, mut unchanged_files) =
        (0usize, 0usize, 0usize, 0usize);

    for file in &disk_files {
        match prev_map.get(file.rel_posix.as_str()) {
            None => {
                added_files += 1;
                let bucket = mod_bucket(&file.rel_posix);
                if prev_mods.contains(&bucket) {
                    updated_mods_set.insert(bucket);
                }
            }
            Some(old) if old.size != file.size || old.mtime != file.mtime => {
                updated_files += 1;
                let bucket = mod_bucket(&file.rel_posix);
                if prev_mods.contains(&bucket) {
                    updated_mods_set.insert(bucket);
                }
            }
            Some(_) => unchanged_files += 1,
        }
    }
    for file in prev_files {
        if !disk_map.contains_key(file.path.as_str()) {
            removed_files += 1;
            let bucket = mod_bucket(&file.path);
            if next_mods.contains(&bucket) {
                updated_mods_set.insert(bucket);
            }
        }
    }

    let (events_changed, settings_changed) = match &prev_meta {
        None => (false, false),
        Some(prev) => {
            // Publishing itself reports a signing key that cannot be read.
            let key = Some(&config.paths.repo_key)
                .filter(|path| !path.as_os_str().is_empty())
                .and_then(|path| load_signing_key(path).ok())
                .map(|key| hex_encode(key.verifying_key().as_bytes()));
            let next = documents(&config.repo_config(repository), key.clone())?;
            (
                prev.events.blake3 != next.events_blake3,
                prev.autoconfig.blake3 != next.autoconfig_blake3
                    || prev.servers != next.hosted.servers
                    || prev.public_key != key,
            )
        }
    };

    Ok(RepoDiffPreview {
        next_revision: prev_meta.map_or(1, |m| m.revision + 1),
        added_mods,
        updated_mods: updated_mods_set.into_iter().collect(),
        removed_mods,
        added_files,
        updated_files,
        removed_files,
        unchanged_files,
        total_files: disk_files.len(),
        total_bytes,
        warnings,
        blockers,
        events_changed,
        settings_changed,
    })
}

/// What clients read besides the file list, as it would be published.
struct Documents {
    events: Vec<u8>,
    events_blake3: String,
    autoconfig: Vec<u8>,
    autoconfig_blake3: String,
    autoconfig_doc: AutoConfig,
    /// The settings without the secrets that stay private.
    hosted: RepoConfig,
}

fn documents(repo_cfg: &RepoConfig, public_key: Option<String>) -> Result<Documents, String> {
    let events = serde_json::to_vec_pretty(&EventsDoc {
        schema: SCHEMA,
        default_event: repo_cfg.default_event.trim().to_owned(),
        addon_groups: repo_cfg.addon_groups.clone(),
        events: repo_cfg.events.clone(),
    })
    .map_err(|error| error.to_string())?;
    let mut hosted = repo_cfg.clone();
    if hosted.strip_auth_on_publish {
        hosted.auth = None;
        for server in &mut hosted.servers {
            server.password.clear();
        }
    }
    let autoconfig_doc = build_autoconfig(&hosted, public_key);
    let autoconfig =
        serde_json::to_vec_pretty(&autoconfig_doc).map_err(|error| error.to_string())?;
    Ok(Documents {
        events_blake3: blake3::hash(&events).to_hex().to_string(),
        events,
        autoconfig_blake3: blake3::hash(&autoconfig).to_hex().to_string(),
        autoconfig,
        autoconfig_doc,
        hosted,
    })
}

fn remove_dir_safe(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn compute_changelog(
    revision: u64,
    built_at: String,
    note: String,
    prev: &[ManifestFile],
    next: &[ManifestFile],
    total_bytes: u64,
) -> ChangelogEntry {
    let prev_map: HashMap<&str, &ManifestFile> =
        prev.iter().map(|file| (file.path.as_str(), file)).collect();
    let next_map: HashMap<&str, &ManifestFile> =
        next.iter().map(|file| (file.path.as_str(), file)).collect();

    let prev_mods: BTreeSet<String> = prev.iter().map(|f| mod_bucket(&f.path)).collect();
    let next_mods: BTreeSet<String> = next.iter().map(|f| mod_bucket(&f.path)).collect();

    let added_mods: Vec<String> = next_mods.difference(&prev_mods).cloned().collect();
    let removed_mods: Vec<String> = prev_mods.difference(&next_mods).cloned().collect();
    let mut updated_mods_set = BTreeSet::new();

    let (mut added_files, mut updated_files, mut removed_files) = (0usize, 0usize, 0usize);
    for file in next {
        match prev_map.get(file.path.as_str()) {
            None => {
                added_files += 1;
                let bucket = mod_bucket(&file.path);
                if prev_mods.contains(&bucket) {
                    updated_mods_set.insert(bucket);
                }
            }
            Some(old) if old.blake3 != file.blake3 || old.size != file.size => {
                updated_files += 1;
                let bucket = mod_bucket(&file.path);
                if prev_mods.contains(&bucket) {
                    updated_mods_set.insert(bucket);
                }
            }
            Some(_) => {}
        }
    }
    for file in prev {
        if !next_map.contains_key(file.path.as_str()) {
            removed_files += 1;
            let bucket = mod_bucket(&file.path);
            if next_mods.contains(&bucket) {
                updated_mods_set.insert(bucket);
            }
        }
    }

    ChangelogEntry {
        revision,
        built_at,
        note,
        added_mods,
        updated_mods: updated_mods_set.into_iter().collect(),
        removed_mods,
        added_files,
        updated_files,
        removed_files,
        total_bytes,
    }
}

/// Builds the Arma3Sync-style [`AutoConfig`] document for a repository.
pub fn build_autoconfig(repo_cfg: &RepoConfig, public_key: Option<String>) -> AutoConfig {
    let base_url = repo_cfg.base_url.trim().trim_end_matches('/').to_owned();
    let repo_url = if base_url.is_empty() {
        String::new()
    } else {
        format!("{base_url}/{META_DIR}/repo.json")
    };
    let mirrors = repo_cfg
        .mirrors
        .iter()
        .map(|url| url.trim().trim_end_matches('/').to_owned())
        .filter(|url| !url.is_empty())
        .collect();
    let auth = repo_cfg
        .auth
        .as_ref()
        .filter(|auth| !auth.is_empty())
        .cloned();
    AutoConfig {
        schema: SCHEMA,
        name: repo_cfg.name.clone(),
        base_url,
        repo_url,
        mirrors,
        auth,
        max_connections: repo_cfg.max_connections.max(1),
        public_key,
        default_event: repo_cfg.default_event.trim().to_owned(),
        extra_local: repo_cfg.extra_local.clone(),
        launch_options: repo_cfg.launch_options.clone(),
        servers: repo_cfg.servers.clone(),
    }
}

/// Stepoff v0.8.1 compatible `.stepoff` unit onboarding bundle (passwords stripped).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepoffUnitBundle {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub repositories: Vec<StepoffBundleRepo>,
    #[serde(default)]
    pub servers: Vec<StepoffBundleServer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepoffBundleRepo {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modset: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepoffBundleServer {
    pub name: String,
    pub address: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teamspeak_url: Option<String>,
}

/// Builds a sanitized `.stepoff` unit onboarding bundle compatible with Stepoff v0.8.1+.
/// Passwords and credentials are always omitted so the file is safe to share publicly.
pub fn build_stepoff_bundle(
    config: &Config,
    bundle_name: &str,
    only_repository: Option<&str>,
) -> StepoffUnitBundle {
    let mut repositories = Vec::new();
    let mut servers: Vec<StepoffBundleServer> = Vec::new();

    for repo_cfg in &config.repos {
        if only_repository.is_some_and(|only| !repo_cfg.name.eq_ignore_ascii_case(only)) {
            continue;
        }
        let base = repo_cfg.base_url.trim().trim_end_matches('/');
        if !base.is_empty() {
            let modset = (!repo_cfg.default_event.trim().is_empty())
                .then(|| repo_cfg.default_event.trim().to_owned());
            repositories.push(StepoffBundleRepo {
                name: repo_cfg.name.clone(),
                url: format!("{base}/{META_DIR}/{AUTOCONFIG_FILE}"),
                modset,
            });
        }
        for srv in &repo_cfg.servers {
            let host = srv.host.trim();
            if host.is_empty() {
                continue;
            }
            let duplicate = servers.iter().any(|existing| {
                existing.address.eq_ignore_ascii_case(host) && existing.port == srv.port
            });
            if !duplicate {
                let ts = (!srv.teamspeak_url.trim().is_empty())
                    .then(|| srv.teamspeak_url.trim().to_owned());
                servers.push(StepoffBundleServer {
                    name: srv.name.trim().to_owned(),
                    address: host.to_owned(),
                    port: srv.port,
                    teamspeak_url: ts,
                });
            }
        }
    }

    StepoffUnitBundle {
        version: 1,
        name: if bundle_name.trim().is_empty() {
            "Stepon Unit Setup".into()
        } else {
            bundle_name.trim().to_owned()
        },
        repositories,
        servers,
    }
}

/// Exports a Stepoff v0.8.1 `.stepoff` unit onboarding bundle to `destination`.
pub fn export_stepoff_bundle(
    config: &Config,
    bundle_name: &str,
    only_repository: Option<&str>,
    destination: &Path,
) -> Result<(), String> {
    let bundle = build_stepoff_bundle(config, bundle_name, only_repository);
    let bytes = serde_json::to_vec_pretty(&bundle).map_err(|error| error.to_string())?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    fs::write(destination, bytes)
        .map_err(|error| format!("Could not write {}: {error}", destination.display()))
}

/// Exports a standalone `.sorepo` auto-config file to `destination` for drag-and-drop Stepoff import.
pub fn export_sorepo(config: &Config, repository: &str, destination: &Path) -> Result<(), String> {
    let repo_cfg = config.repo_config(repository);
    let public_key = if config.paths.repo_key.as_os_str().is_empty() {
        None
    } else {
        let key = load_signing_key(&config.paths.repo_key)?;
        Some(hex_encode(key.verifying_key().as_bytes()))
    };
    let autoconfig = build_autoconfig(&repo_cfg, public_key);
    let bytes = serde_json::to_vec_pretty(&autoconfig).map_err(|error| error.to_string())?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    fs::write(destination, bytes)
        .map_err(|error| format!("Could not write {}: {error}", destination.display()))
}

const KNOWN_SERVER_ONLY_MODS: [&str; 10] = [
    "@aliveserver",
    "@alive_server",
    "@extdb",
    "@extdb2",
    "@extdb3",
    "@inidbi",
    "@inidbi2",
    "@ocap",
    "@ocap2",
    "@headlessclient",
];

/// Returns warnings for any mod folder inside `repo_dir` that looks like a server-only mod
/// (either matches a known server-only mod or matches an entry in `paths.server_mods` / `server_only` outputs).
pub fn detect_server_only_leaks(config: &Config, repo_dir: &Path) -> Vec<String> {
    let server_mods = crate::server::discover_server_mods(config);
    let mut warnings = Vec::new();
    for mod_name in discover_mods(repo_dir) {
        let leaf = mod_name.rsplit('/').next().unwrap_or(&mod_name);
        let lower = leaf.to_lowercase();
        let known = KNOWN_SERVER_ONLY_MODS.contains(&lower.as_str());
        let configured = server_mods.iter().any(|s| {
            let s_leaf = s.rsplit('/').next().unwrap_or(s);
            s_leaf.eq_ignore_ascii_case(leaf)
        });
        if known || configured {
            warnings.push(format!(
                "'{mod_name}' looks like a server-only mod inside a public repository"
            ));
        }
    }
    warnings
}

fn repo_warnings(config: &Config, repository: &str, repo_dir: &Path) -> Vec<String> {
    let mut warnings = detect_server_only_leaks(config, repo_dir);
    warnings.extend(config.repo_config(repository).problems());
    warnings
}

/// Entries that lead to a Server-Only folder, whatever the link is called. Publishing these
/// would hand server files to every player.
pub fn private_entries(config: &Config, repo_dir: &Path) -> Vec<String> {
    let mut private: Vec<PathBuf> = Vec::new();
    if !config.paths.server_mods.as_os_str().is_empty() {
        private.extend(config.paths.server_mods.canonicalize());
    }
    for output in config.modsets.iter().flat_map(|modset| &modset.outputs) {
        if output.server_only {
            // Left in the public folder from before it was marked Server-Only.
            private.extend(config.paths.output.join(&output.folder).canonicalize());
        }
    }
    WalkDir::new(repo_dir)
        .min_depth(1)
        .max_depth(2)
        .into_iter()
        .filter_entry(|entry| !is_hidden(entry.file_name()))
        .flatten()
        .filter(|entry| entry.path_is_symlink())
        .filter(|entry| {
            entry
                .path()
                .canonicalize()
                .is_ok_and(|target| private.iter().any(|root| target.starts_with(root)))
        })
        .map(|entry| {
            let name = entry.path().strip_prefix(repo_dir).unwrap_or(entry.path());
            format!(
                "'{}' leads to a Server-Only folder. Remove that link or old folder first",
                name.display()
            )
        })
        .collect()
}

/// Size, time, hash and chunks of a file.
type Hashed = (u64, i64, String, Option<Vec<ChunkRecord>>);

/// Hashes of files made before they went live, by their canonical live path.
#[derive(Default)]
pub struct Prehashed(HashMap<PathBuf, Hashed>);

/// Hashes `(staged, live)` files ahead of a swap. Publishing afterwards takes seconds, which
/// keeps the time short in which players could sync files the manifest doesn't know yet.
pub fn prehash(
    files: &[(PathBuf, PathBuf)],
    cancel: &AtomicBool,
    report: &(dyn Fn(u64, u64) + Sync),
) -> Result<Prehashed, String> {
    let params = ChunkParams::default();
    let mut sized = Vec::with_capacity(files.len());
    for (staged, live) in files {
        let info = fs::metadata(staged)
            .map_err(|error| format!("Could not read {}: {error}", staged.display()))?;
        sized.push((staged, live, info.len(), mtime_secs(&info)));
    }
    let total: u64 = sized.iter().map(|(_, _, size, _)| size).sum();
    let done = AtomicU64::new(0);
    let next = AtomicUsize::new(0);
    let found = Mutex::new(HashMap::new());
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let workers = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .min(sized.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some((staged, live, size, mtime)) =
                    sized.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    if failed.lock().unwrap().is_some() {
                        break;
                    }
                    match hash_and_chunk(staged, *size, &params, cancel, |delta| {
                        let now = done.fetch_add(delta, Ordering::Relaxed) + delta;
                        report(now, total);
                    }) {
                        Ok((hash, chunks)) => {
                            let entry = (*size, *mtime, hash, chunks);
                            found.lock().unwrap().insert((*live).clone(), entry);
                        }
                        Err(error) => {
                            failed.lock().unwrap().get_or_insert(error);
                        }
                    }
                }
            });
        }
    });
    match failed.into_inner().unwrap() {
        Some(error) => Err(error),
        None => Ok(Prehashed(found.into_inner().unwrap())),
    }
}

impl Prehashed {
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// Links lead publishing to canonical paths, which only exist once the files are live.
    pub fn now_live(self) -> Self {
        Self(
            self.0
                .into_iter()
                .filter_map(|(path, entry)| Some((path.canonicalize().ok()?, entry)))
                .collect(),
        )
    }

    fn get(&self, file: &DiskFile) -> Option<(String, Option<Vec<ChunkRecord>>)> {
        if self.0.is_empty() {
            return None;
        }
        let (size, mtime, hash, chunks) = self.0.get(&file.disk_path.canonicalize().ok()?)?;
        (*size == file.size && *mtime == file.mtime).then(|| (hash.clone(), chunks.clone()))
    }
}

fn mtime_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs() as i64)
}

/// Keeps the window and a scheduled run from publishing one repository at the same time.
fn lock_repo(repo_dir: &Path) -> Result<crate::engine::LockGuard, String> {
    use fs2::FileExt;
    if !repo_dir.is_dir() {
        return Err(format!("{} was not found", repo_dir.display()));
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(repo_dir.join(".stepon-publish.lock"))
        .map_err(|error| format!("Could not write to {}: {error}", repo_dir.display()))?;
    file.try_lock_exclusive()
        .map_err(|_| "Another Stepon is already publishing this repository".to_owned())?;
    Ok(crate::engine::LockGuard(file))
}

/// Takes a repository out of use: its folder moves to `<repos>/.removed`. Returns the new place.
/// Nothing is deleted, because the folder can hold mods that exist nowhere else.
pub fn put_away(config: &Config, repository: &str) -> Result<PathBuf, String> {
    let known = crate::server::repositories(config).map_err(|error| error.to_string())?;
    if !known.iter().any(|name| name == repository) {
        return Err(format!("Repository {repository} was not found"));
    }
    let folder = config.paths.repos.join(repository);
    // Windows can't move a folder with an open file in it, so the lock is only a check.
    drop(lock_repo(&folder)?);
    let removed = config.paths.repos.join(".removed");
    let place = std::iter::once(repository.to_owned())
        .chain((2..).map(|number| format!("{repository} ({number})")))
        .map(|name| removed.join(name))
        .find(|place| fs::symlink_metadata(place).is_err())
        .expect("numbers don't run out");
    fs::create_dir_all(&removed)
        .and_then(|()| fs::rename(&folder, &place))
        .map_err(|error| format!("Could not move {} away: {error}", folder.display()))?;
    Ok(place)
}

/// Publishes (or updates) `<repos>/<repository>/.stepoff-repo/` atomically.
pub fn publish(
    config: &Config,
    repository: &str,
    note: &str,
    cancel: &AtomicBool,
    report: &(dyn Fn(RepoProgress) + Sync),
) -> Result<Published, String> {
    publish_with(
        config,
        repository,
        note,
        &Prehashed::default(),
        cancel,
        report,
    )
}

/// [`publish`], reusing hashes from [`prehash`].
pub fn publish_with(
    config: &Config,
    repository: &str,
    note: &str,
    prehashed: &Prehashed,
    cancel: &AtomicBool,
    report: &(dyn Fn(RepoProgress) + Sync),
) -> Result<Published, String> {
    let repo_dir = config.paths.repos.join(repository);
    let repo_cfg: RepoConfig = config.repo_config(repository);
    let _lock = lock_repo(&repo_dir)?;
    let private = private_entries(config, &repo_dir);
    if !private.is_empty() {
        return Err(private.join("; "));
    }
    let signing_key = if config.paths.repo_key.as_os_str().is_empty() {
        None
    } else {
        Some(load_signing_key(&config.paths.repo_key)?)
    };
    let params = ChunkParams::default();

    let emit_lock = Mutex::new(());
    let last_at = Mutex::new(Instant::now() - Duration::from_secs(1));
    let emit = |progress: RepoProgress| {
        if let RepoProgress::At(done, total) = progress {
            let mut last = last_at.lock().unwrap();
            if done < total && last.elapsed() < Duration::from_millis(50) {
                return;
            }
            *last = Instant::now();
        }
        let _guard = emit_lock.lock().unwrap();
        report(progress);
    };
    let log = |line: String| emit(RepoProgress::Log(line));

    log(format!("scan    {repository}"));
    let warnings = repo_warnings(config, repository, &repo_dir);
    for warning in &warnings {
        log(format!("warn    {warning}"));
    }
    let disk_files = walk_repo_files(&repo_dir)?;
    let total_bytes: u64 = disk_files.iter().map(|file| file.size).sum();

    let meta_dir = repo_dir.join(META_DIR);
    let prev_meta = read_json::<RepoMeta>(&meta_dir.join("repo.json"))?;
    let prev_manifest = read_json::<Manifest>(&meta_dir.join("manifest.json"))?;
    let prev_changelogs = read_json::<ChangelogsDoc>(&meta_dir.join("changelogs.json"))?;
    let prev_files = prev_manifest
        .as_ref()
        .map(|doc| doc.files.as_slice())
        .unwrap_or(&[]);
    let prev_by_path: HashMap<&str, &ManifestFile> = prev_files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let same_chunk_params = prev_meta.as_ref().is_some_and(|meta| meta.chunks == params);

    let staging_dir = repo_dir.join(STAGING_DIR);
    remove_dir_safe(&staging_dir)
        .map_err(|error| format!("Could not clear repo staging: {error}"))?;
    let staging_chunks = staging_dir.join(CHUNKS_DIR);
    fs::create_dir_all(&staging_chunks)
        .map_err(|error| format!("Could not create repo staging: {error}"))?;

    let mut result = publish_staged(
        &repo_dir,
        &meta_dir,
        &staging_dir,
        &staging_chunks,
        &repo_cfg,
        signing_key.as_ref(),
        &params,
        prev_meta.as_ref(),
        prev_files,
        &prev_by_path,
        prev_changelogs,
        same_chunk_params,
        &disk_files,
        total_bytes,
        note,
        prehashed,
        cancel,
        &emit,
    );
    if let Ok(published) = &mut result {
        published.warnings = warnings;
    }
    if result
        .as_ref()
        .map_or(true, |published| published.unchanged)
    {
        let _ = remove_dir_safe(&staging_dir);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn publish_staged(
    repo_dir: &Path,
    meta_dir: &Path,
    staging_dir: &Path,
    staging_chunks: &Path,
    repo_cfg: &RepoConfig,
    signing_key: Option<&SigningKey>,
    params: &ChunkParams,
    prev_meta: Option<&RepoMeta>,
    prev_files: &[ManifestFile],
    prev_by_path: &HashMap<&str, &ManifestFile>,
    prev_changelogs: Option<ChangelogsDoc>,
    same_chunk_params: bool,
    disk_files: &[DiskFile],
    total_bytes: u64,
    note: &str,
    prehashed: &Prehashed,
    cancel: &AtomicBool,
    emit: &(dyn Fn(RepoProgress) + Sync),
) -> Result<Published, String> {
    let log = |line: String| emit(RepoProgress::Log(line));
    let old_chunks_dir = meta_dir.join(CHUNKS_DIR);

    // Partition files into cached-unchanged vs needs-hashing.
    let mut slots: Vec<Option<ManifestFile>> = vec![None; disk_files.len()];
    let mut to_hash: Vec<usize> = Vec::new();
    let mut reused_chunks: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut reused_files = 0usize;
    let mut reused_bytes = 0u64;

    for (index, file) in disk_files.iter().enumerate() {
        if let Some(prev) = prev_by_path.get(file.rel_posix.as_str())
            && prev.size == file.size
            && prev.mtime == file.mtime
            && same_chunk_params
        {
            let needs_chunks = file.size >= params.threshold;
            let chunk_ok = match (needs_chunks, &prev.chunks_blake3) {
                (false, None) => true,
                (true, Some(_)) => {
                    let old_chunk = old_chunks_dir.join(format!("{}.chunks", prev.blake3));
                    if old_chunk.is_file() {
                        reused_chunks.insert(prev.blake3.clone(), old_chunk);
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if chunk_ok {
                slots[index] = Some((*prev).clone());
                reused_files += 1;
                reused_bytes += file.size;
                continue;
            }
        }
        to_hash.push(index);
    }

    log(format!(
        "index   {} files ({reused_files} cached, {} to hash)",
        disk_files.len(),
        to_hash.len()
    ));

    // Carry forward reused chunk files into staging (hardlink or copy).
    for (hash, src) in &reused_chunks {
        let dst = staging_chunks.join(format!("{hash}.chunks"));
        if fs::hard_link(src, &dst).is_err() {
            fs::copy(src, &dst)
                .map_err(|error| format!("Could not carry chunk index {hash}: {error}"))?;
        }
    }

    let done_bytes = AtomicU64::new(reused_bytes);
    if reused_bytes > 0 {
        emit(RepoProgress::At(reused_bytes, total_bytes));
    }

    if !to_hash.is_empty() {
        let workers = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .min(to_hash.len());
        let next = AtomicUsize::new(0);
        let results: Vec<Mutex<Option<ManifestFile>>> =
            (0..to_hash.len()).map(|_| Mutex::new(None)).collect();
        let first_error: Mutex<Option<String>> = Mutex::new(None);
        let stop = AtomicBool::new(false);
        let chunk_write_lock = Mutex::new(());

        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        if cancel.load(Ordering::Relaxed) {
                            let mut err = first_error.lock().unwrap();
                            if err.is_none() {
                                *err = Some("Cancelled".into());
                            }
                            stop.store(true, Ordering::Relaxed);
                            break;
                        }
                        let work_idx = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&file_idx) = to_hash.get(work_idx) else {
                            break;
                        };
                        let file = &disk_files[file_idx];
                        let progress = |delta| {
                            let now = done_bytes.fetch_add(delta, Ordering::Relaxed) + delta;
                            emit(RepoProgress::At(now, total_bytes));
                        };
                        let hashed = match prehashed.get(file) {
                            Some(known) => {
                                progress(file.size);
                                Ok(known)
                            }
                            None => {
                                hash_and_chunk(&file.disk_path, file.size, params, cancel, progress)
                            }
                        };
                        match hashed {
                            Ok((file_hash, maybe_chunks)) => {
                                let chunks_blake3 = if let Some(chunks) = maybe_chunks {
                                    let encoded = encode_chunks(&chunks);
                                    let chunk_hash = blake3::hash(&encoded).to_hex().to_string();
                                    let dst = staging_chunks.join(format!("{file_hash}.chunks"));
                                    // Two identical files may share the same content hash.
                                    let _guard = chunk_write_lock.lock().unwrap();
                                    if !dst.exists()
                                        && let Err(error) = fs::write(&dst, &encoded)
                                    {
                                        let mut err = first_error.lock().unwrap();
                                        if err.is_none() {
                                            *err = Some(format!(
                                                "Could not write chunk index: {error}"
                                            ));
                                        }
                                        stop.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                    Some(chunk_hash)
                                } else {
                                    None
                                };
                                *results[work_idx].lock().unwrap() = Some(ManifestFile {
                                    path: file.rel_posix.clone(),
                                    size: file.size,
                                    blake3: file_hash,
                                    mtime: file.mtime,
                                    chunks_blake3,
                                });
                            }
                            Err(error) => {
                                let mut err = first_error.lock().unwrap();
                                if err.is_none() {
                                    *err = Some(error);
                                }
                                stop.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                });
            }
        });
        if let Some(error) = first_error.into_inner().unwrap() {
            return Err(error);
        }
        for (work_idx, &file_idx) in to_hash.iter().enumerate() {
            slots[file_idx] = results[work_idx].lock().unwrap().take();
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }

    let manifest_files: Vec<ManifestFile> = slots.into_iter().flatten().collect();
    let chunked_files = manifest_files
        .iter()
        .filter(|file| file.chunks_blake3.is_some())
        .count();

    let revision = prev_meta.map_or(1, |meta| meta.revision + 1);
    let built_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    // Write manifest.json (compact for smaller size & faster Stepoff parsing) + manifest.json.gz
    let manifest_doc = Manifest {
        schema: SCHEMA,
        revision,
        files: manifest_files.clone(),
    };
    let manifest_bytes = serde_json::to_vec(&manifest_doc).map_err(|error| error.to_string())?;
    let manifest_blake3 = blake3::hash(&manifest_bytes).to_hex().to_string();
    fs::write(staging_dir.join("manifest.json"), &manifest_bytes)
        .map_err(|error| format!("Could not write manifest.json: {error}"))?;

    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&manifest_bytes)
        .map_err(|error| format!("Could not compress manifest: {error}"))?;
    let manifest_gz = encoder
        .finish()
        .map_err(|error| format!("Could not finish gzip: {error}"))?;
    let manifest_gz_blake3 = blake3::hash(&manifest_gz).to_hex().to_string();
    fs::write(staging_dir.join("manifest.json.gz"), &manifest_gz)
        .map_err(|error| format!("Could not write manifest.json.gz: {error}"))?;

    // Groups, events and the client settings (without the secrets that stay private).
    let public_key = signing_key.map(|key| hex_encode(key.verifying_key().as_bytes()));
    let Documents {
        events: events_bytes,
        events_blake3,
        autoconfig: autoconfig_bytes,
        autoconfig_blake3,
        autoconfig_doc,
        hosted: hosted_cfg,
    } = documents(repo_cfg, public_key.clone())?;
    fs::write(staging_dir.join("events.json"), &events_bytes)
        .map_err(|error| format!("Could not write events.json: {error}"))?;
    fs::write(staging_dir.join(AUTOCONFIG_FILE), &autoconfig_bytes)
        .map_err(|error| format!("Could not write {AUTOCONFIG_FILE}: {error}"))?;

    // Publishing the same thing again would make every client fetch the metadata for nothing.
    let same = |name: &str, hash: &str| {
        fs::read(meta_dir.join(name))
            .is_ok_and(|bytes| blake3::hash(&bytes).to_hex().as_str() == hash)
    };
    if let Some(prev) = prev_meta
        && note.trim().is_empty()
        && prev_files == manifest_files
        && prev.name == repo_cfg.name
        && prev.public_key == public_key
        && prev.chunks == *params
        && prev.events.blake3 == events_blake3
        && prev.autoconfig.blake3 == autoconfig_blake3
        && prev.servers == hosted_cfg.servers
        && same("manifest.json", &prev.manifest.blake3)
        && same("manifest.json.gz", &prev.manifest.gzip_blake3)
        && same("events.json", &prev.events.blake3)
        && same(AUTOCONFIG_FILE, &prev.autoconfig.blake3)
        && same("changelogs.json", &prev.changelogs.blake3)
        && published_signature_ok(meta_dir, public_key.as_deref())
    {
        log(format!("same    rev {} is still current", prev.revision));
        return Ok(Published {
            revision: prev.revision,
            total_files: manifest_files.len(),
            total_bytes,
            hashed_files: to_hash.len(),
            reused_files,
            chunked_files,
            signed: signing_key.is_some(),
            unchanged: true,
            public_key,
            warnings: Vec::new(),
        });
    }

    // Write changelogs.json
    let mut entries = prev_changelogs.map(|doc| doc.entries).unwrap_or_default();
    let entry = compute_changelog(
        revision,
        built_at.clone(),
        note.trim().to_owned(),
        prev_files,
        &manifest_files,
        total_bytes,
    );
    entries.insert(0, entry);
    entries.truncate(MAX_CHANGELOGS);
    let changelogs_doc = ChangelogsDoc {
        schema: SCHEMA,
        entries,
    };
    let changelogs_bytes =
        serde_json::to_vec_pretty(&changelogs_doc).map_err(|error| error.to_string())?;
    let changelogs_blake3 = blake3::hash(&changelogs_bytes).to_hex().to_string();
    fs::write(staging_dir.join("changelogs.json"), &changelogs_bytes)
        .map_err(|error| format!("Could not write changelogs.json: {error}"))?;

    // Write repo.json (+ optional repo.sig)
    let repo_meta = RepoMeta {
        schema: SCHEMA,
        name: repo_cfg.name.clone(),
        revision,
        built_at,
        total_files: manifest_files.len() as u64,
        total_bytes,
        base_url: autoconfig_doc.base_url.clone(),
        mirrors: autoconfig_doc.mirrors.clone(),
        max_connections: autoconfig_doc.max_connections,
        default_event: autoconfig_doc.default_event.clone(),
        servers: hosted_cfg.servers.clone(),
        extra_local: repo_cfg.extra_local.clone(),
        public_key: public_key.clone(),
        chunks: params.clone(),
        autoconfig: FileRef {
            path: AUTOCONFIG_FILE.into(),
            blake3: autoconfig_blake3,
        },
        manifest: ManifestRef {
            path: "manifest.json".into(),
            gzip: "manifest.json.gz".into(),
            blake3: manifest_blake3,
            gzip_blake3: manifest_gz_blake3,
            bytes: manifest_bytes.len() as u64,
            gzip_bytes: manifest_gz.len() as u64,
        },
        events: FileRef {
            path: "events.json".into(),
            blake3: events_blake3,
        },
        changelogs: FileRef {
            path: "changelogs.json".into(),
            blake3: changelogs_blake3,
        },
    };
    let repo_bytes = serde_json::to_vec_pretty(&repo_meta).map_err(|error| error.to_string())?;
    fs::write(staging_dir.join("repo.json"), &repo_bytes)
        .map_err(|error| format!("Could not write repo.json: {error}"))?;

    if let Some(key) = signing_key {
        let sig = key.sign(&repo_bytes);
        fs::write(
            staging_dir.join("repo.sig"),
            format!("{}\n", hex_encode(&sig.to_bytes())),
        )
        .map_err(|error| format!("Could not write repo.sig: {error}"))?;
        log("sign    Ed25519 signature written to repo.sig".into());
    }

    // Atomic swap into `.stepoff-repo`
    let backup_dir = repo_dir.join(PREVIOUS_DIR);
    remove_dir_safe(&backup_dir)
        .map_err(|error| format!("Could not clear previous metadata: {error}"))?;
    let had_old = meta_dir.exists();
    if had_old {
        fs::rename(meta_dir, &backup_dir)
            .map_err(|error| format!("Could not move old {META_DIR} aside: {error}"))?;
    }
    if let Err(error) = fs::rename(staging_dir, meta_dir) {
        if had_old {
            let _ = fs::rename(&backup_dir, meta_dir);
        }
        return Err(format!("Could not swap {META_DIR} into place: {error}"));
    }
    let _ = remove_dir_safe(&backup_dir);
    log(format!(
        "publish rev {revision} ({} files, {chunked_files} chunked)",
        manifest_files.len()
    ));

    Ok(Published {
        revision,
        total_files: manifest_files.len(),
        total_bytes,
        hashed_files: to_hash.len(),
        reused_files,
        chunked_files,
        signed: signing_key.is_some(),
        unchanged: false,
        public_key,
        warnings: Vec::new(),
    })
}

fn published_signature_ok(meta_dir: &Path, public_key: Option<&str>) -> bool {
    let signature = fs::read_to_string(meta_dir.join("repo.sig"));
    match public_key {
        None => signature.is_err(),
        Some(key) => signature.is_ok_and(|text| {
            fs::read(meta_dir.join("repo.json"))
                .is_ok_and(|bytes| verify_signature(&bytes, &text, key).is_ok())
        }),
    }
}

/// Verifies `.stepoff/` metadata, Ed25519 signature (if signed), chunk indexes,
/// and all repository files on disk.
pub fn check(
    config: &Config,
    repository: &str,
    verify_hashes: bool,
    cancel: &AtomicBool,
    report: &(dyn Fn(RepoProgress) + Sync),
) -> Result<CheckReport, String> {
    let repo_dir = config.paths.repos.join(repository);
    let meta_dir = repo_dir.join(META_DIR);
    let repo_bytes = fs::read(meta_dir.join("repo.json"))
        .map_err(|error| format!("Repository is not published yet: {error}"))?;
    let meta: RepoMeta = serde_json::from_slice(&repo_bytes)
        .map_err(|error| format!("Invalid repo.json: {error}"))?;

    let mut issues = Vec::new();
    if meta.schema != SCHEMA {
        issues.push(format!("Unsupported schema version {}", meta.schema));
    }

    // Verify Ed25519 signature if present.
    let sig_path = meta_dir.join("repo.sig");
    let signed = sig_path.is_file() || meta.public_key.is_some();
    let signature_ok = if signed {
        match (fs::read_to_string(&sig_path), &meta.public_key) {
            (Ok(sig_hex), Some(pub_hex)) => {
                if !config.paths.repo_key.as_os_str().is_empty()
                    && let Ok(local_key) = load_signing_key(&config.paths.repo_key)
                {
                    let expected = hex_encode(local_key.verifying_key().as_bytes());
                    if &expected != pub_hex {
                        issues.push("repo.json public_key differs from configured repo key".into());
                    }
                }
                match verify_signature(&repo_bytes, &sig_hex, pub_hex) {
                    Ok(()) => Some(true),
                    Err(error) => {
                        issues.push(error);
                        Some(false)
                    }
                }
            }
            (Err(_), Some(_)) => {
                issues.push("repo.sig is missing".into());
                Some(false)
            }
            (Ok(_), None) => {
                issues.push("repo.sig exists but repo.json has no public_key".into());
                Some(false)
            }
            (Err(_), None) => None,
        }
    } else {
        None
    };

    // Verify manifest, gzip manifest, events, and changelogs hashes.
    let manifest_bytes = fs::read(meta_dir.join(&meta.manifest.path))
        .map_err(|error| format!("Missing {}: {error}", meta.manifest.path))?;
    if blake3::hash(&manifest_bytes).to_hex().as_str() != meta.manifest.blake3 {
        issues.push("manifest.json hash does not match repo.json".into());
    }
    match fs::read(meta_dir.join(&meta.manifest.gzip)) {
        Ok(gz_bytes) => {
            if blake3::hash(&gz_bytes).to_hex().as_str() != meta.manifest.gzip_blake3 {
                issues.push("manifest.json.gz hash does not match repo.json".into());
            } else {
                let mut decoder = GzDecoder::new(gz_bytes.as_slice());
                let mut unpacked = Vec::new();
                if decoder.read_to_end(&mut unpacked).is_err() || unpacked != manifest_bytes {
                    issues.push("manifest.json.gz does not decompress to manifest.json".into());
                }
            }
        }
        Err(_) => issues.push(format!("Missing {}", meta.manifest.gzip)),
    }
    for file_ref in [&meta.autoconfig, &meta.events, &meta.changelogs] {
        match fs::read(meta_dir.join(&file_ref.path)) {
            Ok(bytes) => {
                if blake3::hash(&bytes).to_hex().as_str() != file_ref.blake3 {
                    issues.push(format!("{} hash does not match repo.json", file_ref.path));
                }
            }
            Err(_) => issues.push(format!("Missing {}", file_ref.path)),
        }
    }

    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("Invalid manifest.json: {error}"))?;
    let disk_files = walk_repo_files(&repo_dir)?;
    let disk_map: HashMap<&str, &DiskFile> = disk_files
        .iter()
        .map(|file| (file.rel_posix.as_str(), file))
        .collect();
    let manifest_paths: BTreeSet<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();

    for disk in &disk_files {
        if !manifest_paths.contains(disk.rel_posix.as_str()) {
            issues.push(format!("Unpublished file: {}", disk.rel_posix));
        }
    }

    let total_bytes: u64 = manifest.files.iter().map(|file| file.size).sum();
    let done_bytes = AtomicU64::new(0);
    let emit_lock = Mutex::new(());
    let last_at = Mutex::new(Instant::now() - Duration::from_secs(1));
    let emit = |progress: RepoProgress| {
        if let RepoProgress::At(done, total) = progress {
            let mut last = last_at.lock().unwrap();
            if done < total && last.elapsed() < Duration::from_millis(50) {
                return;
            }
            *last = Instant::now();
        }
        let _guard = emit_lock.lock().unwrap();
        report(progress);
    };
    let file_issues: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .min(manifest.files.len().max(1));

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(entry) = manifest.files.get(index) else {
                        break;
                    };
                    let Some(disk) = disk_map.get(entry.path.as_str()) else {
                        file_issues
                            .lock()
                            .unwrap()
                            .push(format!("Missing file: {}", entry.path));
                        continue;
                    };
                    if disk.size != entry.size {
                        file_issues.lock().unwrap().push(format!(
                            "Size changed: {} (expected {}, found {})",
                            entry.path, entry.size, disk.size
                        ));
                    } else if verify_hashes {
                        let dummy_params = ChunkParams {
                            threshold: u64::MAX,
                            ..ChunkParams::default()
                        };
                        match hash_and_chunk(
                            &disk.disk_path,
                            disk.size,
                            &dummy_params,
                            cancel,
                            |delta| {
                                let now = done_bytes.fetch_add(delta, Ordering::Relaxed) + delta;
                                emit(RepoProgress::At(now, total_bytes));
                            },
                        ) {
                            Ok((found_hash, _)) if found_hash != entry.blake3 => {
                                file_issues
                                    .lock()
                                    .unwrap()
                                    .push(format!("Hash mismatch: {}", entry.path));
                            }
                            Err(error) if error != "Cancelled" => {
                                file_issues.lock().unwrap().push(error);
                            }
                            _ => {}
                        }
                    } else {
                        let now = done_bytes.fetch_add(entry.size, Ordering::Relaxed) + entry.size;
                        emit(RepoProgress::At(now, total_bytes));
                    }

                    if let Some(expected_chunk_hash) = &entry.chunks_blake3 {
                        let chunk_path = meta_dir
                            .join(CHUNKS_DIR)
                            .join(format!("{}.chunks", entry.blake3));
                        match fs::read(&chunk_path) {
                            Ok(bytes) => {
                                if blake3::hash(&bytes).to_hex().as_str() != expected_chunk_hash {
                                    file_issues.lock().unwrap().push(format!(
                                        "Chunk index hash mismatch for {}",
                                        entry.path
                                    ));
                                } else if let Err(error) = decode_chunks(&bytes) {
                                    file_issues.lock().unwrap().push(format!(
                                        "Corrupt chunk index for {}: {error}",
                                        entry.path
                                    ));
                                }
                            }
                            Err(_) => {
                                file_issues
                                    .lock()
                                    .unwrap()
                                    .push(format!("Missing chunk index for {}", entry.path));
                            }
                        }
                    }
                }
            });
        }
    });

    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    issues.extend(file_issues.into_inner().unwrap());

    Ok(CheckReport {
        revision: meta.revision,
        signed,
        signature_ok,
        issues,
        checked_files: manifest.files.len(),
    })
}
