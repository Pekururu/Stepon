//! Repository links, server keys and the Workshop folder.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::SystemTime,
};

use walkdir::WalkDir;

use crate::{
    config::{Config, Copy, Link},
    engine::{find_child_ci, resolve_source_path},
};

/// Only Windows requires administrator rights (or Developer Mode) to create directory symlinks.
pub const LINKS_NEED_ELEVATION: bool = cfg!(windows);

// ---------- links ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkState {
    Absent,
    Linked,
    /// Points somewhere else, or its target is gone.
    Broken,
    /// A real folder or file. Never touched.
    Real,
}

pub fn repositories(config: &Config) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(&config.paths.repos)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ignored = &config.options.ignored_repos;
        if entry.file_type()?.is_dir()
            && entry.path() != config.paths.output
            && !name.starts_with('.')
            && !ignored
                .iter()
                .any(|other| other.eq_ignore_ascii_case(&name))
        {
            names.push(name);
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

pub fn link_state(config: &Config, repository: &str, link: &Link) -> LinkState {
    let path = config.paths.repos.join(repository).join(&link.name);
    let Ok(info) = fs::symlink_metadata(&path) else {
        return LinkState::Absent;
    };
    if !info.file_type().is_symlink() {
        return LinkState::Real;
    }
    match (path.canonicalize(), config.link_target(link).canonicalize()) {
        (Ok(found), Ok(wanted)) if found == wanted => LinkState::Linked,
        _ => LinkState::Broken,
    }
}

pub fn unlink(config: &Config, repository: &str, link: &Link) -> Result<(), String> {
    let path = config.paths.repos.join(repository).join(&link.name);
    match link_state(config, repository, link) {
        LinkState::Absent => Ok(()),
        LinkState::Real => Err(format!("{} is a real folder, not a link", path.display())),
        // Removing a symlink removes only the link itself, never what it points to.
        _ => {
            #[cfg(windows)]
            let removed = fs::remove_dir(&path);
            #[cfg(not(windows))]
            let removed = fs::remove_file(&path);
            removed.map_err(|error| format!("Could not remove the link: {error}"))
        }
    }
}

pub fn link(config: &Config, repository: &str, link: &Link) -> Result<(), String> {
    let target = config.link_target(link);
    if !target.is_dir() {
        return Err(format!(
            "{} doesn't exist yet. Build it first",
            target.display()
        ));
    }
    if link_state(config, repository, link) == LinkState::Linked {
        return Ok(());
    }
    unlink(config, repository, link)?;
    let path = config.paths.repos.join(repository).join(&link.name);
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_dir(&target, &path);
    #[cfg(not(windows))]
    let created = std::os::unix::fs::symlink(&target, &path);
    created.map_err(|error| {
        #[cfg(windows)]
        if error.raw_os_error() == Some(1314) {
            return "Windows needs administrator rights to make links. Restart the app as administrator"
                .into();
        }
        format!("Could not make the link: {error}")
    })
}

/// On Windows, only administrators can list `System32/config`.
/// On Unix, symlinks do not require administrator privileges.
pub fn elevated() -> bool {
    #[cfg(windows)]
    {
        std::env::var_os("SystemRoot")
            .is_some_and(|root| fs::read_dir(Path::new(&root).join("System32/config")).is_ok())
    }
    #[cfg(not(windows))]
    {
        true
    }
}

// ---------- keys ----------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum KeyState {
    Missing,
    /// On the server with other contents.
    Differs,
    Unused,
    Installed,
}

#[derive(Clone)]
pub struct Key {
    pub name: String,
    pub source: Option<PathBuf>,
    pub needed_by: BTreeSet<String>,
    pub state: KeyState,
}

fn bikeys(folder: &Path, depth: usize, skip_optionals: bool) -> Vec<PathBuf> {
    WalkDir::new(folder)
        .max_depth(depth)
        .into_iter()
        .filter_entry(|entry| {
            if !skip_optionals || entry.depth() == 0 {
                return true;
            }
            !(entry.file_type().is_dir()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("optionals"))
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("bikey"))
        })
        .collect()
}

/// Every key a modset needs, plus the ones on the server that none does.
/// Skips `optionals/` subfolders inside Workshop/source mods unless a mod explicitly
/// references a path inside `optionals`, and respects `options.ignored_keys`.
pub fn keys(config: &Config) -> Result<Vec<Key>, String> {
    // Deduplicate source folders before walking so shared Workshop mods are only scanned once.
    // Value is `(needed_by_set, skip_optionals)`.
    let mut root_users: HashMap<PathBuf, (BTreeSet<String>, bool)> = HashMap::new();
    let mut direct_keys: Vec<(PathBuf, String)> = Vec::new();

    for path in bikeys(&config.paths.game_keys, 1, false) {
        direct_keys.push((path, "Base game".into()));
    }
    let own_bikey = {
        let candidate = config.paths.private_key.with_extension("bikey");
        if candidate.is_file() {
            Some(candidate)
        } else {
            candidate
                .parent()
                .zip(candidate.file_name())
                .map(|(dir, name)| find_child_ci(dir, &name.to_string_lossy()))
                .filter(|path| path.is_file())
        }
    };
    for modset in &config.modsets {
        // Server-only outputs are never loaded by clients, so their keys are not required on the server.
        for item in modset
            .outputs
            .iter()
            .filter(|output| !output.server_only)
            .flat_map(|output| output.active())
        {
            if item.sign {
                if let Some(key) = &own_bikey {
                    direct_keys.push((key.clone(), modset.name.clone()));
                }
            } else if item.copy != Copy::File {
                let uses_optional = item
                    .source
                    .split(['\\', '/'])
                    .any(|seg| seg.eq_ignore_ascii_case("optionals"));
                if uses_optional {
                    // Also scan the specific optional folder itself for any optional-specific bikey.
                    let opt_path = resolve_source_path(config, &item.source);
                    let entry = root_users
                        .entry(opt_path)
                        .or_insert_with(|| (BTreeSet::new(), false));
                    entry.0.insert(modset.name.clone());
                    entry.1 = false;
                }
                // A mod inside another mod shares the outer one's keys (without pulling unrelated optionals).
                let root = item.workshop_id().unwrap_or(&item.source);
                let path = resolve_source_path(config, root);
                let entry = root_users
                    .entry(path)
                    .or_insert_with(|| (BTreeSet::new(), true));
                entry.0.insert(modset.name.clone());
            }
        }
    }
    for link in &config.links {
        if let Some(id) = crate::config::workshop_id(&link.target) {
            let entry = root_users
                .entry(config.paths.workshop.join(id))
                .or_insert_with(|| (BTreeSet::new(), true));
            entry.0.insert("Links".into());
        }
    }

    for profile in &config.servers {
        for raw in &profile.extra_mods {
            if let Some(id) = crate::config::workshop_id(raw) {
                root_users
                    .entry(config.paths.workshop.join(id))
                    .or_insert_with(|| (BTreeSet::new(), true))
                    .0
                    .insert(profile.name.clone());
            }
        }
    }
    let roots: Vec<(PathBuf, BTreeSet<String>, bool)> = root_users
        .into_iter()
        .map(|(path, (users, skip_opt))| (path, users, skip_opt))
        .collect();
    let scanned_roots: Vec<(Vec<PathBuf>, BTreeSet<String>)> = if roots.len() <= 2 {
        roots
            .into_iter()
            .map(|(path, users, skip_opt)| (bikeys(&path, usize::MAX, skip_opt), users))
            .collect()
    } else {
        let workers = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .clamp(2, 8)
            .min(roots.len());
        let next = AtomicUsize::new(0);
        let results: Vec<std::sync::Mutex<Option<Vec<PathBuf>>>> = (0..roots.len())
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((path, _, skip_opt)) = roots.get(index) else {
                            break;
                        };
                        *results[index].lock().unwrap() = Some(bikeys(path, usize::MAX, *skip_opt));
                    }
                });
            }
        });
        roots
            .into_iter()
            .zip(results)
            .map(|((_, users, _), found)| (found.into_inner().unwrap().unwrap_or_default(), users))
            .collect()
    };

    let is_ignored = |name: &str| {
        config
            .options
            .ignored_keys
            .iter()
            .any(|ignored| ignored.eq_ignore_ascii_case(name))
    };

    let mut found: BTreeMap<String, Key> = BTreeMap::new();
    let mut need = |path: PathBuf, by: &str| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if is_ignored(&name) {
            return;
        }
        found
            .entry(name.to_lowercase())
            .or_insert_with(|| Key {
                name,
                source: Some(path),
                needed_by: BTreeSet::new(),
                state: KeyState::Missing,
            })
            .needed_by
            .insert(by.into());
    };
    for (path, by) in direct_keys {
        need(path, &by);
    }
    for (paths, users) in scanned_roots {
        for path in paths {
            for by in &users {
                need(path.clone(), by);
            }
        }
    }

    let server = &config.paths.server_keys;
    if !server.is_dir() {
        return Err(format!("{} was not found", server.display()));
    }
    for path in bikeys(server, 1, false) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if is_ignored(&name) {
            continue;
        }
        match found.get_mut(&name.to_lowercase()) {
            Some(key) => {
                let source = key.source.as_ref().expect("needed keys have a source");
                key.state = match (fs::read(source), fs::read(&path)) {
                    (Ok(wanted), Ok(present)) if wanted == present => KeyState::Installed,
                    _ => KeyState::Differs,
                };
            }
            None => {
                found.insert(
                    name.to_lowercase(),
                    Key {
                        name,
                        source: None,
                        needed_by: BTreeSet::new(),
                        state: KeyState::Unused,
                    },
                );
            }
        }
    }
    let mut keys: Vec<_> = found.into_values().collect();
    keys.sort_by_key(|key| key.state);
    Ok(keys)
}

/// Copies missing and changed keys to the server. Changed ones are backed up first.
pub fn install_keys(config: &Config, keys: &[Key], backup: &Path) -> Result<usize, String> {
    let mut count = 0;
    for key in keys {
        let (Some(source), KeyState::Missing | KeyState::Differs) = (&key.source, key.state) else {
            continue;
        };
        let target = config.paths.server_keys.join(&key.name);
        if key.state == KeyState::Differs {
            back_up(&target, backup)?;
        }
        fs::copy(source, &target)
            .map_err(|error| format!("Could not copy {}: {error}", key.name))?;
        count += 1;
    }
    Ok(count)
}

fn back_up(path: &Path, backup: &Path) -> Result<(), String> {
    fs::create_dir_all(backup)
        .and_then(|()| fs::copy(path, backup.join(path.file_name().unwrap_or_default())))
        .map(|_| ())
        .map_err(|error| format!("Could not back up {}: {error}", path.display()))
}

pub fn remove_unused_keys(config: &Config, keys: &[Key], backup: &Path) -> Result<usize, String> {
    let mut count = 0;
    for key in keys.iter().filter(|key| key.state == KeyState::Unused) {
        let path = config.paths.server_keys.join(&key.name);
        back_up(&path, backup)?;
        fs::remove_file(&path)
            .map_err(|error| format!("Could not remove {}: {error}", key.name))?;
        count += 1;
    }
    Ok(count)
}

// ---------- Workshop ----------

pub struct WorkshopMod {
    pub id: String,
    pub name: String,
    pub used_in: BTreeSet<String>,
    pub modified: Option<SystemTime>,
}

/// The title from a mod's `meta.cpp`, which Steam writes next to every Workshop mod.
fn title(folder: &Path) -> Option<String> {
    let meta = find_child_ci(folder, "meta.cpp");
    let text = String::from_utf8_lossy(&fs::read(meta).ok()?).into_owned();
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("name"))?;
    Some(line.split('"').nth(1)?.to_owned()).filter(|name| !name.is_empty())
}

pub fn workshop(config: &Config) -> Vec<WorkshopMod> {
    let mut entries: BTreeMap<String, (Option<String>, BTreeSet<String>)> = BTreeMap::new();
    let mut add = |id: &str, name: Option<&str>, by: Option<&str>| {
        let entry = entries
            .entry(id.to_owned())
            .or_insert_with(|| (None, BTreeSet::new()));
        if entry.0.is_none() {
            entry.0 = name.map(str::to_owned);
        }
        entry.1.extend(by.map(str::to_owned));
    };
    for modset in &config.modsets {
        // Include both client+server and server-only outputs so Workshop mods used by
        // server-only outputs stay tracked as In Use and get updated by SteamCMD.
        for item in modset.outputs.iter().flat_map(|output| output.active()) {
            if let Some(id) = item.workshop_id() {
                // "@ace_nomedical" lives inside ACE; let ACE's own title win.
                let name = (id == item.source).then_some(item.name.as_str());
                add(id, name, Some(&modset.name));
            }
        }
    }
    for link in &config.links {
        if let Some(id) = crate::config::workshop_id(&link.target) {
            add(id, Some(&link.name), Some("Links"));
        }
    }
    for profile in &config.servers {
        for raw in profile.extra_mods.iter().chain(&profile.server_mods) {
            if let Some(id) = crate::config::workshop_id(raw) {
                add(id, None, Some(&profile.name));
            }
        }
    }
    for entry in fs::read_dir(&config.paths.workshop)
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if crate::config::workshop_id(&name).is_some() {
            add(&name, None, None);
        }
    }

    let items: Vec<_> = entries.into_iter().collect();
    let mut mods: Vec<WorkshopMod> = if items.len() <= 8 {
        items
            .into_iter()
            .map(|(id, (fallback, used_in))| read_workshop_mod(config, id, fallback, used_in))
            .collect()
    } else {
        let workers = std::thread::available_parallelism()
            .map_or(4, |count| count.get())
            .clamp(2, 8)
            .min(items.len());
        let next = AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<WorkshopMod>>> = (0..items.len())
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((id, (fallback, used_in))) = items.get(index) else {
                            break;
                        };
                        *slots[index].lock().unwrap() = Some(read_workshop_mod(
                            config,
                            id.clone(),
                            fallback.clone(),
                            used_in.clone(),
                        ));
                    }
                });
            }
        });
        slots
            .into_iter()
            .filter_map(|slot| slot.into_inner().unwrap())
            .collect()
    };
    mods.sort_by_key(|item| item.name.to_lowercase());
    mods
}

fn read_workshop_mod(
    config: &Config,
    id: String,
    fallback: Option<String>,
    used_in: BTreeSet<String>,
) -> WorkshopMod {
    let folder = config.paths.workshop.join(&id);
    let name = title(&folder).or(fallback).unwrap_or_else(|| id.clone());
    let modified = fs::metadata(&folder).and_then(|info| info.modified()).ok();
    WorkshopMod {
        id,
        name,
        used_in,
        modified,
    }
}

/// Discovers available server-only mod folders from `paths.server_mods` and any
/// `server_only` outputs configured in `modsets`.
pub fn discover_server_mods(config: &Config) -> Vec<String> {
    let mut found = if !config.paths.server_mods.as_os_str().is_empty() {
        crate::repo::discover_mods(&config.paths.server_mods)
    } else {
        Vec::new()
    };
    for output in config
        .modsets
        .iter()
        .flat_map(|m| &m.outputs)
        .filter(|o| o.server_only)
    {
        if !found
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&output.folder))
        {
            found.push(output.folder.clone());
        }
    }
    found.sort_by_key(|name| name.to_lowercase());
    found
}

/// Resolve public destinations using existing link aliases when supplied.
/// A conflicting entry is never repaired implicitly during deployment.
pub fn public_links(
    config: &Config,
    repository: &str,
    selected: &[String],
) -> Result<Vec<Link>, String> {
    config.validate()?;
    if !repositories(config)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|r| r == repository)
    {
        return Err("Select an existing repository".into());
    }
    let mut links = Vec::new();
    for m in config.modsets.iter().filter(|m| selected.contains(&m.name)) {
        for o in m
            .outputs
            .iter()
            .filter(|o| !o.server_only && o.active().next().is_some())
        {
            let link = config
                .links
                .iter()
                .find(|l| l.target == o.folder)
                .cloned()
                .unwrap_or_else(|| Link {
                    name: o.folder.clone(),
                    target: o.folder.clone(),
                });
            if config
                .links
                .iter()
                .any(|l| l.name.eq_ignore_ascii_case(&link.name) && l.target != link.target)
                || matches!(
                    link_state(config, repository, &link),
                    LinkState::Broken | LinkState::Real
                )
            {
                return Err(format!(
                    "{} already has a different target. Review Links first.",
                    link.name
                ));
            }
            links.push(link);
        }
    }
    Ok(links)
}
pub fn create_public_links(
    config: &Config,
    repository: &str,
    links: &[Link],
) -> Result<(), String> {
    let selected: Vec<_> = config
        .modsets
        .iter()
        .filter(|m| {
            m.outputs
                .iter()
                .any(|o| links.iter().any(|l| l.target == o.folder))
        })
        .map(|m| m.name.clone())
        .collect();
    let allowed = public_links(config, repository, &selected)?;
    for l in links {
        if !allowed
            .iter()
            .any(|a| a.target == l.target && a.name == l.name)
            || config.link_target(l) != config.paths.output.join(&l.target)
        {
            return Err(format!("{} is not a public output", l.target));
        }
        let target = config.link_target(l);
        if target.is_symlink()
            || config
                .paths
                .server_mods
                .canonicalize()
                .is_ok_and(|private| {
                    target
                        .canonicalize()
                        .is_ok_and(|path| path.starts_with(private))
                })
        {
            return Err(format!("{} must be a public build directory", l.target));
        }
        if !target.is_dir() {
            return Err(format!("Build {} before linking", l.target));
        }
    }
    let mut created = Vec::new();
    for l in links {
        if link_state(config, repository, l) == LinkState::Linked {
            continue;
        }
        let target = config.link_target(l);
        let path = config.paths.repos.join(repository).join(&l.name);
        #[cfg(windows)]
        let result = std::os::windows::fs::symlink_dir(target, path);
        #[cfg(unix)]
        let result = std::os::unix::fs::symlink(target, path);
        if let Err(e) = result {
            for added in created {
                if link_state(config, repository, added) == LinkState::Linked {
                    let _ = unlink(config, repository, added);
                }
            }
            return Err(format!("Cannot link {}: {e}", l.name));
        }
        created.push(l);
    }
    Ok(())
}

// ---------- installed mods ----------

/// A mod on disk that can go into a modset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    /// What [`crate::config::Mod::source`] needs to be.
    pub source: String,
    pub own: bool,
    /// A single PBO instead of a mod folder.
    pub file: bool,
}

/// Mods in the Workshop folder and in the own sources folder.
pub fn installed(config: &Config, workshop: &[WorkshopMod]) -> Vec<Installed> {
    let mut found: Vec<Installed> = workshop
        .iter()
        .filter(|item| item.modified.is_some())
        .map(|item| Installed {
            name: item.name.clone(),
            source: item.id.clone(),
            own: false,
            file: false,
        })
        .collect();
    let base = &config.paths.sources;
    let mut walk = WalkDir::new(base)
        .min_depth(1)
        .max_depth(3)
        .follow_links(true)
        .into_iter();
    while let Some(entry) = walk.next() {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let folder = entry.file_type().is_dir();
        if folder && name.starts_with('.') {
            walk.skip_current_dir();
            continue;
        }
        let file = !folder
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("pbo"));
        let is_mod = folder && find_child_ci(entry.path(), "addons").is_dir();
        if is_mod {
            // Its PBOs are part of the mod.
            walk.skip_current_dir();
        }
        if !file && !is_mod {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(base) else {
            continue;
        };
        let source = relative
            .iter()
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        // A number-only folder would be taken for a Workshop ID.
        if crate::config::workshop_id(&source).is_none() {
            found.push(Installed {
                name,
                source,
                own: true,
                file,
            });
        }
    }
    found.sort_by_key(|item| item.name.to_lowercase());
    found
}
