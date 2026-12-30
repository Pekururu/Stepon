//! Checks, builds and restores modsets. Live folders are only touched by the final swap.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use walkdir::WalkDir;

use crate::{
    config::{Config, Copy, Mod, Modset, Output, Owned, State},
    sign::{self, PrivateKey},
};

const STAGING: &str = ".staging";
const PREVIOUS: &str = ".previous";
/// Files at or above this size can be reused from the live build via reflink/hardlink
/// when their size and exact modification timestamp still match the source.
const REUSE_MIN_BYTES: u64 = 64 * 1024;
const COPY_BUF_BYTES: usize = 1024 * 1024;

pub const STEPS: [&str; 5] = [
    "Check sources",
    "Copy to staging",
    "Sign PBOs",
    "Verify signatures",
    "Swap into place",
];

pub enum Progress {
    /// Index into [`STEPS`].
    Step(usize),
    /// Work done and total within the step.
    At(u64, u64),
    Log(String),
}

struct Source {
    path: PathBuf,
    /// Relative to `paths.output`.
    target: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    modified_secs: u64,
}

struct Planned {
    root: PathBuf,
    source: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    sign: bool,
    owner: usize,
    target: PathBuf,
}

/// One PBO that two mods bring along. Only the later one ends up in the build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    pub file: String,
    pub winner: String,
    pub loser: String,
}

#[derive(Default)]
pub struct Plan {
    /// Keyed by `(is_server_only, lowercase target)`: differing case refers to the same file
    /// on Windows and merges consistently on Unix as well.
    files: BTreeMap<(bool, String), Planned>,
    pub missing: Vec<String>,
    pub clashes: Vec<Clash>,
    /// Each found mod's key and source stamp.
    pub stamps: BTreeMap<String, String>,
    /// `(output_root, unit_rel_path)` pairs.
    units: Vec<(PathBuf, PathBuf)>,
    /// Mod names by owner.
    names: Vec<String>,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.files.values().map(|file| file.size).sum()
    }

    /// Bytes that staging has to write, by output root.
    pub fn staging_need(&self) -> BTreeMap<PathBuf, u64> {
        let mut need = BTreeMap::new();
        for file in self.files.values() {
            if !can_reuse_live(&file.root.join(&file.target), file) {
                *need.entry(file.root.clone()).or_insert(0) += file.size;
            }
        }
        need
    }
}

/// `*` matches any run of characters; case is ignored.
pub fn matches(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.to_lowercase(), name.to_lowercase());
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut parts: Vec<_> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// Identifies a mod with every setting that changes what gets built.
pub fn key(output: &Output, item: &Mod) -> String {
    format!(
        "{}|{}|{}|{}|{:?}|{}|{}",
        output.folder,
        output.server_only,
        item.source,
        item.into,
        item.copy,
        item.sign,
        item.exclude.join(";")
    )
}

fn is(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

/// Resolves a single child entry case-insensitively when exact casing isn't found on Unix.
pub(crate) fn find_child_ci(parent: &Path, name: &str) -> PathBuf {
    let exact = parent.join(name);
    if exact.exists() {
        return exact;
    }
    #[cfg(not(windows))]
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if file_name.to_string_lossy().eq_ignore_ascii_case(name) {
                return entry.path();
            }
        }
    }
    exact
}

/// Resolves a relative source path below `base`, matching path segments case-insensitively on Unix.
pub(crate) fn resolve_source_path(config: &Config, source: &str) -> PathBuf {
    let exact = config.source(source);
    if exact.exists() {
        return exact;
    }
    #[cfg(not(windows))]
    {
        let base = if crate::config::workshop_id(source).is_some() {
            &config.paths.workshop
        } else {
            &config.paths.sources
        };
        let mut current = base.to_path_buf();
        for segment in source.split(['\\', '/']).filter(|part| !part.is_empty()) {
            current = find_child_ci(&current, segment);
        }
        current
    }
    #[cfg(windows)]
    exact
}

/// Canonicalizes a relative target path's parent directories against earlier planned directories
/// so `addons` and `Addons` merge into a single folder on case-sensitive filesystems.
fn canonicalize_dirs(dirs: &mut HashMap<String, PathBuf>, target: &Path) -> PathBuf {
    let Some(parent) = target.parent() else {
        return target.to_path_buf();
    };
    let Some(file_name) = target.file_name() else {
        return target.to_path_buf();
    };
    let mut resolved = PathBuf::new();
    let mut key = String::new();
    for component in parent.components() {
        if let Component::Normal(part) = component {
            let part_str = part.to_string_lossy();
            if !key.is_empty() {
                key.push('/');
            }
            key.push_str(&part_str.to_lowercase());
            resolved = dirs
                .entry(key.clone())
                .or_insert_with(|| resolved.join(part))
                .clone();
        }
    }
    resolved.join(file_name)
}

/// Every file a mod contributes. `None` when the source isn't there.
fn sources(config: &Config, output: &Output, item: &Mod) -> io::Result<Option<Vec<Source>>> {
    let root = resolve_source_path(config, &item.source);
    let base = if item.into.is_empty() {
        PathBuf::from(&output.folder)
    } else {
        crate::config::join_rel(Path::new(&output.folder), &item.into)
    };
    let (from, to) = match item.copy {
        Copy::File => (root, base.join("Addons")),
        Copy::Pbos | Copy::Addons => (find_child_ci(&root, "addons"), base.join("Addons")),
        Copy::Mod => (root, base),
    };
    if item.copy == Copy::File && !from.is_file() || item.copy != Copy::File && !from.is_dir() {
        return Ok(None);
    }
    let depth = if item.copy == Copy::Pbos {
        1
    } else {
        usize::MAX
    };
    let mut found = Vec::new();
    for entry in WalkDir::new(&from).max_depth(depth).sort_by_file_name() {
        let entry = entry.map_err(io::Error::from)?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy();
        if item.copy == Copy::Pbos && !is(path, "pbo")
            || item.sign && is(path, "bisign")
            || item.exclude.iter().any(|pattern| matches(pattern, &name))
        {
            continue;
        }
        let info = entry.metadata().map_err(io::Error::from)?;
        let relative = match item.copy {
            Copy::File => Path::new(entry.file_name()),
            _ => path.strip_prefix(&from).expect("walked below its root"),
        };
        let modified = info.modified().ok();
        let modified_secs = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs());
        found.push(Source {
            path: path.to_owned(),
            target: to.join(relative),
            size: info.len(),
            modified,
            modified_secs,
        });
    }
    // Steam leaves empty folders behind; own folders may be empty on purpose.
    let empty = found.is_empty() && (item.workshop_id().is_some() || item.copy == Copy::Pbos);
    Ok((!empty).then_some(found))
}

/// What a build of `modset` would do. `only` limits it to one output folder.
pub fn plan(config: &Config, modset: &Modset, only: Option<&str>) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let mut dirs_normal: HashMap<String, PathBuf> = HashMap::new();
    let mut dirs_server: HashMap<String, PathBuf> = HashMap::new();

    // Gather active (output, mod) work items in deterministic order, then scan sources
    // in parallel when a modset has many mods.
    let mut active_outputs: Vec<(&Output, PathBuf)> = Vec::new();
    let mut work: Vec<(usize, &Output, &Mod)> = Vec::new();
    for output in &modset.outputs {
        if only.is_some_and(|only| only != output.folder) || output.active().next().is_none() {
            continue;
        }
        let out_idx = active_outputs.len();
        let root = config.output_root(output).to_path_buf();
        plan.units.push((root.clone(), output.unit()));
        active_outputs.push((output, root));
        for item in output.active() {
            work.push((out_idx, output, item));
        }
    }

    type SourceScan = Result<Option<Vec<Source>>, String>;
    let scanned: Vec<SourceScan> = if work.len() <= 4 {
        work.iter()
            .map(|(_, output, item)| {
                sources(config, output, item)
                    .map_err(|error| format!("Could not read {}: {error}", item.name))
            })
            .collect()
    } else {
        let workers = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .clamp(2, 8)
            .min(work.len());
        let next = AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<SourceScan>>> =
            (0..work.len()).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        let Some((_, output, item)) = work.get(idx) else {
                            break;
                        };
                        let res = sources(config, output, item)
                            .map_err(|error| format!("Could not read {}: {error}", item.name));
                        *slots[idx].lock().unwrap() = Some(res);
                    }
                });
            }
        });
        slots
            .into_iter()
            .map(|slot| slot.into_inner().unwrap().expect("scanned work item"))
            .collect()
    };

    for ((out_idx, output, item), files_res) in work.into_iter().zip(scanned) {
        let root = &active_outputs[out_idx].1;
        let dirs = if output.server_only {
            &mut dirs_server
        } else {
            &mut dirs_normal
        };
        let owner = plan.names.len();
        plan.names.push(item.name.clone());
        let Some(files) = files_res? else {
            plan.missing.push(item.name.clone());
            continue;
        };
        let bytes: u64 = files.iter().map(|file| file.size).sum();
        let newest = files
            .iter()
            .map(|file| file.modified_secs)
            .max()
            .unwrap_or(0);
        plan.stamps.insert(
            key(output, item),
            format!("{}:{bytes}:{newest}", files.len()),
        );
        for file in files {
            let mut target = canonicalize_dirs(dirs, &file.target);
            let id = target.to_string_lossy().to_lowercase();
            let map_key = (output.server_only, id.clone());
            let mut existing_target = None;
            if let Some(old) = plan.files.get(&map_key) {
                // Preserve existing casing when overwriting, matching Windows NTFS behavior.
                existing_target = Some(old.target.clone());
                if is(&target, "pbo") && old.owner != owner {
                    plan.clashes.push(Clash {
                        file: target
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into(),
                        winner: item.name.clone(),
                        loser: plan.names[old.owner].clone(),
                    });
                    // The replaced PBO's signature would no longer match.
                    let signature = format!("{id}.");
                    let so = output.server_only;
                    plan.files.retain(|(other_so, other), prev| {
                        *other_so != so
                            || prev.owner == owner
                            || !(other.starts_with(&signature) && other.ends_with(".bisign"))
                    });
                }
            }
            if let Some(previous) = existing_target {
                target = previous;
            }
            plan.files.insert(
                map_key,
                Planned {
                    root: root.clone(),
                    source: file.path,
                    size: file.size,
                    modified: file.modified,
                    sign: item.sign && is(&target, "pbo"),
                    owner,
                    target,
                },
            );
        }
    }
    Ok(plan)
}

fn sign_external(config: &Config, pbo: &Path) -> Result<(), String> {
    let mut command = Command::new(&config.paths.signer);
    command.arg(&config.paths.private_key).arg(pbo);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let name = pbo.file_name().unwrap_or_default().to_string_lossy();
    let output = command
        .output()
        .map_err(|error| format!("Could not start signer: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let message = [output.stderr, output.stdout].concat();
        let message = String::from_utf8_lossy(&message);
        Err(format!("Signer failed on {name}: {}", message.trim()))
    }
}

/// Names of the signed PBOs that have no signature beside them.
fn unsigned(modset_name: &str, signed: &[&Planned]) -> io::Result<Vec<String>> {
    let mut folders: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut bad = Vec::new();
    for file in signed {
        let path = file.root.join(STAGING).join(modset_name).join(&file.target);
        let folder = path.parent().expect("file in a folder").to_owned();
        if !folders.contains_key(&folder) {
            let names = fs::read_dir(&folder)?
                .map(|entry| Ok(entry?.file_name().to_string_lossy().to_lowercase()))
                .collect::<io::Result<_>>()?;
            folders.insert(folder.clone(), names);
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let prefix = format!("{name}.");
        if !folders[&folder]
            .iter()
            .any(|other| other.starts_with(&prefix) && other.ends_with(".bisign"))
        {
            bad.push(name);
        }
    }
    Ok(bad)
}

/// Checks every signature beside the signed PBOs against its PBO, and with the built-in signer
/// against our own key. Returns how many were checked and the problems found.
fn check_signatures(
    modset_name: &str,
    signed: &[&Planned],
    native: Option<&PrivateKey>,
    cancel: &AtomicBool,
    on_done: &(dyn Fn(u64) + Sync),
) -> (usize, Vec<String>) {
    let expected = native.map(|key| {
        let mut bytes = Vec::new();
        let _ = key.write_public_key(&mut bytes);
        bytes
    });
    let next = AtomicUsize::new(0);
    let checked = AtomicUsize::new(0);
    let done = AtomicU64::new(0);
    let problems = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .min(signed.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(file) = signed.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let pbo = file.root.join(STAGING).join(modset_name).join(&file.target);
                    for signature in signatures_of(&pbo) {
                        match (sign::verify_pbo(&pbo, &signature), &expected) {
                            (Ok(key), Some(wanted)) if key != *wanted => {
                                problems.lock().unwrap().push(format!(
                                    "{} was made with another key",
                                    signature.file_name().unwrap_or_default().to_string_lossy()
                                ));
                            }
                            (Ok(_), _) => {
                                checked.fetch_add(1, Ordering::Relaxed);
                            }
                            (Err(error), _) => problems.lock().unwrap().push(error),
                        }
                    }
                    on_done(done.fetch_add(1, Ordering::Relaxed) + 1);
                }
            });
        }
    });
    (
        checked.load(Ordering::Relaxed),
        problems.into_inner().unwrap(),
    )
}

fn signatures_of(pbo: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(name)) = (pbo.parent(), pbo.file_name()) else {
        return Vec::new();
    };
    let prefix = format!("{}.", name.to_string_lossy().to_lowercase());
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with(&prefix) && name.ends_with(".bisign")
        })
        .map(|entry| entry.path())
        .collect()
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_symlink() => {
            #[cfg(windows)]
            {
                fs::remove_dir(path).or_else(|_| fs::remove_file(path))
            }
            #[cfg(not(windows))]
            {
                fs::remove_file(path)
            }
        }
        Ok(info) if info.file_type().is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn shift(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to.parent().expect("never a drive root"))?;
    fs::rename(from, to)
}

/// Renames every pair in order, or none of them. Pairs whose source doesn't exist are skipped.
fn exchange(moves: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let mut done: Vec<&(PathBuf, PathBuf)> = Vec::new();
    let mut run = || -> io::Result<()> {
        for pair in moves {
            if fs::symlink_metadata(&pair.0).is_ok() {
                shift(&pair.0, &pair.1)?;
                done.push(pair);
            }
        }
        Ok(())
    };
    let Err(error) = run() else {
        return Ok(());
    };
    let mut stuck = Vec::new();
    for (from, to) in done.iter().rev() {
        if let Err(undo) = fs::rename(to, from) {
            stuck.push(format!(
                "{} is now in {} ({undo})",
                from.display(),
                to.display()
            ));
        }
    }
    if stuck.is_empty() {
        Err(format!(
            "The live folders are in use, so nothing was replaced: {error}"
        ))
    } else {
        Err(format!(
            "The swap failed ({error}) and not everything could be moved back: {}",
            stuck.join("; ")
        ))
    }
}

pub struct LockGuard(pub(crate) fs::File);

impl Drop for LockGuard {
    fn drop(&mut self) {
        // Explicit unlock releases the flock immediately on Unix even if another thread
        // is mid-fork() before execve() closes O_CLOEXEC descriptors.
        let _ = self.0.unlock();
    }
}

/// Held while a build or restore runs, so two windows can't work on the same folders.
fn lock(output: &Path) -> Result<LockGuard, String> {
    use fs2::FileExt;
    let file = fs::create_dir_all(output)
        .and_then(|()| {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(output.join(".stepon.lock"))
        })
        .map_err(|error| format!("Could not write to {}: {error}", output.display()))?;
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(LockGuard(file)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err("Another Stepon window is already building".to_owned());
            }
            Err(error) => {
                #[cfg(windows)]
                if matches!(error.raw_os_error(), Some(33 | 32)) {
                    return Err("Another Stepon window is already building".to_owned());
                }
                return Err(format!("Could not lock {}: {error}", output.display()));
            }
        }
    }
}

fn can_reuse_live(live: &Path, file: &Planned) -> bool {
    if file.size < REUSE_MIN_BYTES {
        return false;
    }
    let Some(wanted_time) = file.modified else {
        return false;
    };
    let Ok(meta) = fs::metadata(live) else {
        return false;
    };
    meta.is_file() && meta.len() == file.size && meta.modified().ok() == Some(wanted_time)
}

enum StageMethod {
    Reused,
    Reflinked,
    Copied,
}

fn stage_file(
    file: &Planned,
    target: &Path,
    live: &Path,
    buf: &mut Vec<u8>,
    allow_reflink: &AtomicBool,
    cancel: &AtomicBool,
    on_bytes: impl Fn(u64),
) -> Result<StageMethod, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled. The live modset was not changed".to_owned());
    }
    if can_reuse_live(live, file)
        && (reflink_copy::reflink(live, target).is_ok() || fs::hard_link(live, target).is_ok())
    {
        on_bytes(file.size);
        return Ok(StageMethod::Reused);
    }
    if allow_reflink.load(Ordering::Relaxed) {
        match reflink_copy::reflink(&file.source, target) {
            Ok(()) => {
                if let Some(modified) = file.modified
                    && let Ok(handle) = File::options().write(true).open(target)
                {
                    let _ = handle.set_modified(modified);
                }
                on_bytes(file.size);
                return Ok(StageMethod::Reflinked);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices
                ) =>
            {
                allow_reflink.store(false, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }

    let mut copy = || -> Result<(), String> {
        let mut reader = File::open(&file.source)
            .map_err(|error| format!("Could not read {}: {error}", file.source.display()))?;
        let mut writer = File::create(target)
            .map_err(|error| format!("Could not create {}: {error}", target.display()))?;
        let needed = COPY_BUF_BYTES.min(file.size.max(4096) as usize);
        if buf.len() < needed {
            buf.resize(needed, 0);
        }
        let chunk_buf = &mut buf[..needed];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled. The live modset was not changed".to_owned());
            }
            let read = reader
                .read(chunk_buf)
                .map_err(|error| format!("Could not copy {}: {error}", file.source.display()))?;
            if read == 0 {
                break;
            }
            writer
                .write_all(&chunk_buf[..read])
                .map_err(|error| format!("Could not copy {}: {error}", file.source.display()))?;
            on_bytes(read as u64);
        }
        if let Some(modified) = file.modified {
            let _ = writer.set_modified(modified);
        }
        Ok(())
    };
    copy()?;
    Ok(StageMethod::Copied)
}

/// Attempts to reuse an existing live `.bisign` for a reused unchanged PBO when the
/// live `.bisign` matches the active private key's exact public-key header and is at least
/// as recent as the PBO itself.
fn try_reuse_live_bisign(
    live_pbo: &Path,
    staged_pbo: &Path,
    authority: &str,
    expected_pubkey_header: &[u8],
) -> bool {
    let Some(file_name) = live_pbo.file_name() else {
        return false;
    };
    let mut bisign_name = file_name.to_os_string();
    bisign_name.push(format!(".{authority}.bisign"));
    let live_sig = live_pbo.with_file_name(&bisign_name);
    let Ok(sig_meta) = fs::metadata(&live_sig) else {
        return false;
    };
    let Ok(pbo_meta) = fs::metadata(live_pbo) else {
        return false;
    };
    if !sig_meta.is_file() || sig_meta.len() < expected_pubkey_header.len() as u64 {
        return false;
    }
    if let (Ok(sig_time), Ok(pbo_time)) = (sig_meta.modified(), pbo_meta.modified())
        && sig_time < pbo_time
    {
        return false;
    }
    // Verify the embedded BI public key prefix matches the active private key.
    let Ok(mut f) = File::open(&live_sig) else {
        return false;
    };
    let mut header = vec![0u8; expected_pubkey_header.len()];
    if f.read_exact(&mut header).is_err() || header != expected_pubkey_header {
        return false;
    }
    let staged_sig = staged_pbo.with_file_name(&bisign_name);
    reflink_copy::reflink(&live_sig, &staged_sig).is_ok()
        || fs::hard_link(&live_sig, &staged_sig).is_ok()
        || fs::copy(&live_sig, &staged_sig).is_ok()
}

pub struct Built {
    pub files: usize,
    pub signed: usize,
    pub skipped: Vec<String>,
    pub stamps: BTreeMap<String, String>,
}

impl Built {
    pub fn detail(&self) -> String {
        let mut detail = format!("{} files, {} signed", self.files, self.signed);
        if !self.skipped.is_empty() {
            detail += &format!(", skipped {}", self.skipped.join(", "));
        }
        detail
    }
}

fn modset_roots(config: &Config, modset: &Modset, only: Option<&str>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for output in &modset.outputs {
        if only.is_some_and(|only| only != output.folder) {
            continue;
        }
        let root = config.output_root(output).to_path_buf();
        if !root.as_os_str().is_empty() && !roots.contains(&root) {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        roots.push(config.paths.output.clone());
    }
    roots
}

/// Keeps other Stepon windows and command line runs out of the output folders.
pub fn lock_outputs(config: &Config, modsets: &[&Modset]) -> Result<Vec<LockGuard>, String> {
    config.validate()?;
    let mut roots: Vec<PathBuf> = Vec::new();
    for modset in modsets {
        for root in modset_roots(config, modset, None) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    roots.iter().map(|root| lock(root)).collect()
}

pub fn build(
    config: &Config,
    modset: &Modset,
    only: Option<&str>,
    skip_missing: bool,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Sync),
) -> Result<Built, String> {
    config.validate()?;
    let roots = modset_roots(config, modset, only);
    let _locks: Vec<_> = roots
        .iter()
        .map(|root| lock(root))
        .collect::<Result<_, _>>()?;
    let staged = stage(config, modset, only, skip_missing, cancel, report)?;
    let mut built = commit(config, vec![staged], report)?;
    Ok(built.remove(0).1)
}

/// A finished and checked build that is not live yet. Dropping it clears its staging folder.
pub struct Staged {
    modset: String,
    /// `(output_root, unit_rel_path)` pairs.
    units: Vec<(PathBuf, PathBuf)>,
    roots: Vec<PathBuf>,
    built: Option<Built>,
}

impl Staged {
    fn folder(&self, root: &Path) -> PathBuf {
        root.join(STAGING).join(&self.modset)
    }

    /// Staged files that differ from the live ones, each with the path it will get.
    pub fn new_files(&self) -> Vec<(PathBuf, PathBuf)> {
        let mut found = Vec::new();
        for (root, unit) in &self.units {
            let staging = self.folder(root);
            for entry in WalkDir::new(staging.join(unit)).into_iter().flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                let live = root.join(entry.path().strip_prefix(&staging).expect("below staging"));
                let same = match (entry.metadata(), fs::metadata(&live)) {
                    (Ok(new), Ok(old)) => {
                        new.len() == old.len() && new.modified().ok() == old.modified().ok()
                    }
                    _ => false,
                };
                if !same {
                    found.push((entry.into_path(), live));
                }
            }
        }
        found
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        for root in &self.roots {
            let _ = remove(&self.folder(root));
        }
    }
}

/// Puts staged builds live, all of them or none. The caller holds the output locks.
pub fn commit(
    config: &Config,
    mut staged: Vec<Staged>,
    report: &(dyn Fn(Progress) + Sync),
) -> Result<Vec<(String, Built)>, String> {
    report(Progress::Step(4));
    let mut moves = Vec::new();
    let mut replaced = Vec::new();
    for build in &staged {
        for (root, unit) in &build.units {
            let previous = root.join(PREVIOUS).join(&build.modset).join(unit);
            // Kept until everything is live, so a failed swap doesn't cost the last backup.
            let aside = root
                .join(STAGING)
                .join(".replaced")
                .join(&build.modset)
                .join(unit);
            remove(&aside).map_err(|error| format!("Could not clear staging: {error}"))?;
            let live = root.join(unit);
            moves.push((previous.clone(), aside));
            moves.push((live.clone(), previous));
            moves.push((build.folder(root).join(unit), live));
        }
        replaced.extend(
            build
                .roots
                .iter()
                .map(|root| root.join(STAGING).join(".replaced")),
        );
    }
    exchange(&moves)?;
    let warn = |what: &str, result: io::Result<()>| {
        if let Err(error) = result {
            report(Progress::Log(format!("Could not remove {what}: {error}")));
        }
    };
    for folder in &replaced {
        warn("an old backup", remove(folder));
    }
    let mut done = Vec::new();
    for build in &mut staged {
        for (_, unit) in &build.units {
            report(Progress::Log(format!("swap    {}", unit.display())));
        }
        if !config.options.keep_previous {
            for root in &build.roots {
                warn(
                    "the previous build",
                    remove(&root.join(PREVIOUS).join(&build.modset)),
                );
            }
        }
        let built = build.built.take().expect("committed once");
        done.push((build.modset.clone(), built));
    }
    Ok(done)
}

/// Copies, signs and checks a build without touching live folders. The caller holds the locks.
pub fn stage(
    config: &Config,
    modset: &Modset,
    only: Option<&str>,
    skip_missing: bool,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Sync),
) -> Result<Staged, String> {
    let report_lock = Mutex::new(());
    let last_at = Mutex::new(Instant::now() - Duration::from_secs(1));
    let emit = |progress: Progress| {
        if let Progress::At(done, total) = progress {
            let mut last = last_at.lock().unwrap();
            if done < total && last.elapsed() < Duration::from_millis(50) {
                return;
            }
            *last = Instant::now();
        }
        let _guard = report_lock.lock().unwrap();
        report(progress);
    };
    let log = |line: String| emit(Progress::Log(line));
    let stopped = || {
        if cancel.load(Ordering::Relaxed) {
            Err("Cancelled. The live modset was not changed".to_owned())
        } else {
            Ok(())
        }
    };

    emit(Progress::Step(0));
    let plan = plan(config, modset, only)?;
    if plan.units.is_empty() || plan.files.is_empty() {
        return Err("There is nothing to build".into());
    }
    if !plan.missing.is_empty() {
        let names = plan.missing.join(", ");
        if !skip_missing {
            return Err(format!("Missing: {names}"));
        }
        log(format!("skip    {names}"));
    }
    for clash in &plan.clashes {
        log(format!(
            "clash   {}: {} replaces {}",
            clash.file, clash.winner, clash.loser
        ));
    }
    let signed: Vec<_> = plan.files.values().filter(|file| file.sign).collect();
    let native_key = if !signed.is_empty() {
        if !config.paths.private_key.is_file() {
            return Err(format!(
                "{} was not found",
                config.paths.private_key.display()
            ));
        }
        if config.has_external_signer() {
            if !config.paths.signer.is_file() {
                return Err(format!("{} was not found", config.paths.signer.display()));
            }
            None
        } else {
            Some(PrivateKey::load(&config.paths.private_key)?)
        }
    } else {
        None
    };

    let mut roots: Vec<PathBuf> = Vec::new();
    for (root, _) in &plan.units {
        if !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    // Clears the staging folders however this ends.
    let mut staged = Staged {
        modset: modset.name.clone(),
        units: plan.units.clone(),
        roots: roots.clone(),
        built: None,
    };
    for root in &roots {
        remove(&staged.folder(root))
            .map_err(|error| format!("Could not clear staging: {error}"))?;
    }
    let total = plan.bytes();
    let need = plan.staging_need();
    for root in &roots {
        let needed = need.get(root).copied().unwrap_or(0);
        let free = fs2::available_space(root).map_err(|error| error.to_string())?;
        if free < needed {
            return Err(format!(
                "Staging needs {} MB but only {} MB is free",
                needed >> 20,
                free >> 20
            ));
        }
    }
    log(format!(
        "check   {} files from {} mods",
        plan.files.len(),
        plan.stamps.len()
    ));

    emit(Progress::Step(1));
    let mut dirs_to_make: HashSet<PathBuf> = HashSet::new();
    for (root, unit) in &plan.units {
        dirs_to_make.insert(root.join(STAGING).join(&modset.name).join(unit));
    }
    let mut files: Vec<_> = plan.files.values().collect();
    files.sort_by_key(|file| file.owner);
    for file in &files {
        if let Some(parent) = file
            .root
            .join(STAGING)
            .join(&modset.name)
            .join(&file.target)
            .parent()
        {
            dirs_to_make.insert(parent.to_path_buf());
        }
    }
    for dir in dirs_to_make {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }

    let copy_threads = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .clamp(2, 8)
        .min(files.len().max(1));
    let next_file = AtomicUsize::new(0);
    let done_bytes = AtomicU64::new(0);
    let reused_count = AtomicUsize::new(0);
    let reflink_count = AtomicUsize::new(0);
    let reused_targets = Mutex::new(HashSet::<PathBuf>::new());
    let allow_reflink = AtomicBool::new(true);
    let logged_owners = Mutex::new(HashSet::<usize>::new());
    let first_error: Mutex<Option<String>> = Mutex::new(None);
    let stop_copy = AtomicBool::new(false);

    std::thread::scope(|scope| {
        for _ in 0..copy_threads {
            scope.spawn(|| {
                let mut copy_buf = Vec::new();
                while !stop_copy.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        let mut err = first_error.lock().unwrap();
                        if err.is_none() {
                            *err = Some("Cancelled. The live modset was not changed".to_owned());
                        }
                        stop_copy.store(true, Ordering::Relaxed);
                        break;
                    }
                    let index = next_file.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(index) else {
                        break;
                    };
                    if logged_owners.lock().unwrap().insert(file.owner) {
                        let folder = file.target.iter().next().unwrap_or_default();
                        log(format!(
                            "copy    {} to {}",
                            plan.names[file.owner],
                            folder.display()
                        ));
                    }
                    let target = file
                        .root
                        .join(STAGING)
                        .join(&modset.name)
                        .join(&file.target);
                    let live = file.root.join(&file.target);
                    match stage_file(
                        file,
                        &target,
                        &live,
                        &mut copy_buf,
                        &allow_reflink,
                        cancel,
                        |delta| {
                            let now = done_bytes.fetch_add(delta, Ordering::Relaxed) + delta;
                            emit(Progress::At(now, total));
                        },
                    ) {
                        Ok(StageMethod::Reused) => {
                            reused_count.fetch_add(1, Ordering::Relaxed);
                            if file.sign {
                                reused_targets.lock().unwrap().insert(target);
                            }
                        }
                        Ok(StageMethod::Reflinked) => {
                            reflink_count.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(StageMethod::Copied) => {}
                        Err(error) => {
                            let mut err = first_error.lock().unwrap();
                            if err.is_none() {
                                *err = Some(error);
                            }
                            stop_copy.store(true, Ordering::Relaxed);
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
    let reused_targets = reused_targets.into_inner().unwrap();
    let reused = reused_count.load(Ordering::Relaxed);
    let reflinked = reflink_count.load(Ordering::Relaxed);
    if reused > 0 || reflinked > 0 {
        log(format!(
            "fast    {reused} reused from live, {reflinked} reflinked"
        ));
    }

    emit(Progress::Step(2));
    let reused_sigs = AtomicUsize::new(0);
    if !signed.is_empty() {
        let expected_pubkey_header = native_key.as_ref().map(|key| {
            let mut header = Vec::new();
            let _ = key.write_public_key(&mut header);
            header
        });
        let sign_threads = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .min(signed.len());
        let next_sign = AtomicUsize::new(0);
        let done_sign = AtomicU64::new(0);
        let sign_error: Mutex<Option<String>> = Mutex::new(None);
        let stop_sign = AtomicBool::new(false);
        let total_sign = signed.len() as u64;

        std::thread::scope(|scope| {
            for _ in 0..sign_threads {
                scope.spawn(|| {
                    while !stop_sign.load(Ordering::Relaxed) {
                        if cancel.load(Ordering::Relaxed) {
                            let mut err = sign_error.lock().unwrap();
                            if err.is_none() {
                                *err =
                                    Some("Cancelled. The live modset was not changed".to_owned());
                            }
                            stop_sign.store(true, Ordering::Relaxed);
                            break;
                        }
                        let index = next_sign.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = signed.get(index) else {
                            break;
                        };
                        let pbo_path = file
                            .root
                            .join(STAGING)
                            .join(&modset.name)
                            .join(&file.target);
                        let res = match (&native_key, &expected_pubkey_header) {
                            (Some(key), Some(header)) => {
                                let live_pbo = file.root.join(&file.target);
                                if reused_targets.contains(&pbo_path)
                                    && try_reuse_live_bisign(
                                        &live_pbo,
                                        &pbo_path,
                                        key.authority(),
                                        header,
                                    )
                                {
                                    reused_sigs.fetch_add(1, Ordering::Relaxed);
                                    Ok(())
                                } else {
                                    key.sign_pbo(&pbo_path).map(|_| ())
                                }
                            }
                            _ => sign_external(config, &pbo_path),
                        };
                        match res {
                            Ok(()) => {
                                let now = done_sign.fetch_add(1, Ordering::Relaxed) + 1;
                                emit(Progress::At(now, total_sign));
                            }
                            Err(error) => {
                                let mut err = sign_error.lock().unwrap();
                                if err.is_none() {
                                    *err = Some(error);
                                }
                                stop_sign.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                });
            }
        });
        if let Some(error) = sign_error.into_inner().unwrap() {
            return Err(error);
        }
    }
    let signer_kind = if native_key.is_some() {
        "built-in v3"
    } else {
        "external"
    };
    let carried = reused_sigs.load(Ordering::Relaxed);
    if carried > 0 {
        log(format!(
            "sign    {} PBOs ({signer_kind}, {carried} signatures reused)",
            signed.len()
        ));
    } else {
        log(format!("sign    {} PBOs ({signer_kind})", signed.len()));
    }

    emit(Progress::Step(3));
    let bad = unsigned(&modset.name, &signed).map_err(|error| error.to_string())?;
    if !bad.is_empty() {
        return Err(format!("No signature was made for {}", bad.join(", ")));
    }
    let (checked, problems) = check_signatures(
        &modset.name,
        &signed,
        native_key.as_ref(),
        cancel,
        &|done| emit(Progress::At(done, signed.len() as u64)),
    );
    stopped()?;
    if problems.is_empty() {
        log(format!("verify  {checked} signatures match their PBOs"));
    } else if native_key.is_some() {
        return Err(format!("Signature check failed: {}", problems.join("; ")));
    } else {
        // An external signer may use a layout this can't read, so its word counts.
        log(format!(
            "warn    {} of {} signatures from the external signer could not be confirmed: {}",
            problems.len(),
            problems.len() + checked,
            problems[0]
        ));
    }

    staged.built = Some(Built {
        files: plan.files.len(),
        signed: signed.len(),
        skipped: plan.missing,
        stamps: plan.stamps,
    });
    Ok(staged)
}

fn previous_units(config: &Config, modset: &Modset) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    for output in &modset.outputs {
        let root = config.output_root(output);
        if root.as_os_str().is_empty() {
            continue;
        }
        let unit = output.unit();
        if root.join(PREVIOUS).join(&modset.name).join(&unit).is_dir() {
            found.push((root.to_path_buf(), unit));
        }
    }
    found
}

pub fn can_restore(config: &Config, modset: &Modset) -> bool {
    !previous_units(config, modset).is_empty()
}

/// Exchanges the live folders with the previous build; running it twice returns to the start.
pub fn restore(config: &Config, modset: &Modset) -> Result<(), String> {
    config.validate()?;
    let units = previous_units(config, modset);
    if units.is_empty() {
        return Err("There is no previous build".into());
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for (root, _) in &units {
        if !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    let _locks: Vec<_> = roots
        .iter()
        .map(|root| lock(root))
        .collect::<Result<_, _>>()?;

    let mut moves = Vec::new();
    for (root, unit) in &units {
        let aside = root.join(STAGING).join(&modset.name).join(unit);
        let previous = root.join(PREVIOUS).join(&modset.name).join(unit);
        remove(&aside).map_err(|error| error.to_string())?;
        moves.push((root.join(unit), aside.clone()));
        moves.push((previous.clone(), root.join(unit)));
        moves.push((aside, previous));
    }
    exchange(&moves)?;
    for root in &roots {
        remove(&root.join(STAGING).join(&modset.name)).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// A folder Stepon built that no modset builds any more, but that is still live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    pub folder: String,
    pub server_only: bool,
    pub path: PathBuf,
    /// Links to it inside repositories: players still download it through these.
    pub links: Vec<PathBuf>,
}

fn root_of(config: &Config, server_only: bool) -> &Path {
    if server_only {
        &config.paths.server_mods
    } else {
        &config.paths.output
    }
}

/// Finds output folders that were disabled, removed or moved between public and Server-Only.
pub fn leftovers(config: &Config, state: &State) -> Vec<Leftover> {
    let outputs = || config.modsets.iter().flat_map(|modset| &modset.outputs);
    let mut suspects = state.all_owned();
    for output in outputs() {
        for server_only in [false, true] {
            suspects.insert(Owned {
                folder: output.folder.clone(),
                server_only,
            });
        }
    }
    let mut found: Vec<Leftover> = Vec::new();
    for Owned {
        folder,
        server_only,
    } in suspects
    {
        let root = root_of(config, server_only);
        let path = root.join(&folder);
        let wanted = outputs().any(|output| {
            output.server_only == server_only
                && output.folder.eq_ignore_ascii_case(&folder)
                && output.active().next().is_some()
        });
        let plain = !folder.is_empty() && !folder.contains(['/', '\\']) && !folder.starts_with('.');
        if wanted
            || !plain
            || root.as_os_str().is_empty()
            || !fs::symlink_metadata(&path).is_ok_and(|info| info.is_dir())
            || found.iter().any(|other| other.path == path)
        {
            continue;
        }
        let links = links_to(config, &path);
        found.push(Leftover {
            folder,
            server_only,
            path,
            links,
        });
    }
    found
}

fn links_to(config: &Config, target: &Path) -> Vec<PathBuf> {
    let Ok(target) = target.canonicalize() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for repository in crate::server::repositories(config).unwrap_or_default() {
        let folder = config.paths.repos.join(repository);
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_symlink())
                && path.canonicalize().is_ok_and(|to| to == target)
            {
                found.push(path);
            }
        }
    }
    found
}

/// Takes leftovers out of use: their repository links go, and the folders move to the backups,
/// where they stay until those are cleaned.
pub fn retire(config: &Config, state: &State, folders: &[Leftover]) -> Result<usize, String> {
    config.validate()?;
    let mut roots: Vec<&Path> = Vec::new();
    // Anything built again since the question was asked is no longer a leftover.
    let current = leftovers(config, state);
    let folders: Vec<&Leftover> = current
        .iter()
        .filter(|now| folders.iter().any(|asked| asked.path == now.path))
        .collect();
    for item in &folders {
        let root = root_of(config, item.server_only);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let _locks: Vec<_> = roots
        .iter()
        .map(|root| lock(root))
        .collect::<Result<_, _>>()?;
    for item in &folders {
        for link in &item.links {
            remove(link).map_err(|error| {
                format!("Could not remove the link {}: {error}", link.display())
            })?;
        }
        let backup = root_of(config, item.server_only)
            .join(PREVIOUS)
            .join(".removed")
            .join(&item.folder);
        remove(&backup).map_err(|error| format!("Could not clear an old backup: {error}"))?;
        shift(&item.path, &backup)
            .map_err(|error| format!("Could not move {} away: {error}", item.path.display()))?;
    }
    Ok(folders.len())
}

fn dir_size(path: &Path) -> u64 {
    WalkDir::new(path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Returns total disk usage (in bytes) of `.previous` rollback backups across all output roots.
pub fn previous_bytes(config: &Config) -> u64 {
    let mut roots = vec![config.paths.output.clone()];
    if !config.paths.server_mods.as_os_str().is_empty()
        && !roots.contains(&config.paths.server_mods)
    {
        roots.push(config.paths.server_mods.clone());
    }
    roots
        .iter()
        .map(|root| root.join(PREVIOUS))
        .filter(|dir| dir.is_dir())
        .map(|dir| dir_size(&dir))
        .sum()
}

/// Removes `.previous` rollback backups across all output roots, returning bytes freed.
pub fn clean_previous(config: &Config) -> Result<u64, String> {
    config.validate()?;
    let mut roots = vec![config.paths.output.clone()];
    if !config.paths.server_mods.as_os_str().is_empty()
        && !roots.contains(&config.paths.server_mods)
    {
        roots.push(config.paths.server_mods.clone());
    }
    let _locks: Vec<_> = roots
        .iter()
        .filter(|r| r.is_dir())
        .map(|r| lock(r))
        .collect::<Result<_, _>>()?;
    let mut freed = 0u64;
    for root in &roots {
        let prev = root.join(PREVIOUS);
        if prev.is_dir() {
            freed += dir_size(&prev);
            remove(&prev).map_err(|e| format!("Could not remove {}: {e}", prev.display()))?;
        }
    }
    Ok(freed)
}
