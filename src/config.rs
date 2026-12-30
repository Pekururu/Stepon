//! The modset definitions and settings in `config.toml`, and the build state next to it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub paths: Paths,
    #[serde(default)]
    pub options: Options,
    #[serde(default, rename = "modset")]
    pub modsets: Vec<Modset>,
    #[serde(default, rename = "link")]
    pub links: Vec<Link>,
    #[serde(default, rename = "repo", skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<RepoConfig>,
    #[serde(default, rename = "server", skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ServerProfile>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Paths {
    pub workshop: PathBuf,
    pub sources: PathBuf,
    pub output: PathBuf,
    pub repos: PathBuf,
    pub server_keys: PathBuf,
    pub game_keys: PathBuf,
    /// Optional external signer (e.g. `DSSignFile.exe`). Leave empty to use the built-in signer.
    #[serde(default)]
    pub signer: PathBuf,
    pub private_key: PathBuf,
    /// Optional Ed25519 signing key file for `.stepoff-repo/repo.sig`.
    #[serde(default)]
    pub repo_key: PathBuf,
    /// Arma 3 Dedicated Server executable (`arma3server_x64.exe` / `arma3server_x64`).
    #[serde(default)]
    pub server_exe: PathBuf,
    /// Dedicated folder for server-only mods (`-serverMod=`), kept outside public repos.
    #[serde(default)]
    pub server_mods: PathBuf,
    /// SteamCMD executable (`steamcmd.exe` / `steamcmd`) for Workshop & server updates.
    #[serde(default)]
    pub steamcmd: PathBuf,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub stop_on_missing: bool,
    /// Ask GitHub for a newer Stepon when the window opens.
    pub check_for_updates: bool,
    pub keep_previous: bool,
    pub ignored_repos: Vec<String>,
    /// `.bikey` filenames to ignore in Server Keys (neither installed nor removed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_keys: Vec<String>,
    #[serde(default = "default_steamcmd_user")]
    pub steamcmd_user: String,
    /// Optional Discord webhook URL for repo publish & server crash notifications.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub discord_webhook: String,
    #[serde(default = "yes")]
    pub webhook_on_publish: bool,
    #[serde(default = "yes")]
    pub webhook_on_crash: bool,
}

fn default_steamcmd_user() -> String {
    "anonymous".into()
}

impl Default for Options {
    fn default() -> Self {
        Self {
            stop_on_missing: true,
            check_for_updates: true,
            keep_previous: true,
            ignored_repos: Vec::new(),
            ignored_keys: Vec::new(),
            steamcmd_user: default_steamcmd_user(),
            discord_webhook: String::new(),
            webhook_on_publish: true,
            webhook_on_crash: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Modset {
    pub name: String,
    #[serde(default, rename = "output")]
    pub outputs: Vec<Output>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Output {
    /// Folder inside `paths.output` (or `paths.server_mods` when `server_only` is true).
    pub folder: String,
    /// When true, built into `paths.server_mods`, skipped by client Server Keys, and never
    /// linked into public player repositories.
    #[serde(default)]
    pub server_only: bool,
    #[serde(default, rename = "mod")]
    pub mods: Vec<Mod>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Copy {
    /// One file into `Addons`.
    File,
    /// Only the PBOs from the mod's `addons` folder.
    Pbos,
    /// Everything in the mod's `addons` folder.
    Addons,
    /// The whole mod folder.
    Mod,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Mod {
    pub name: String,
    /// Workshop ID (optionally with a path inside it) or a path inside `paths.sources`.
    pub source: String,
    pub copy: Copy,
    /// Subfolder of the output, for mods that stay separate.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub into: String,
    /// Sign with your own key instead of keeping the author's signatures.
    #[serde(default)]
    pub sign: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Link {
    pub name: String,
    /// Folder inside `paths.output`, or a Workshop ID.
    pub target: String,
}

fn default_arma_port() -> u16 {
    2302
}

fn default_max_connections() -> u32 {
    6
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerEntry {
    pub name: String,
    pub host: String,
    #[serde(default = "default_arma_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Optional event name bound to this favorite server for auto-selecting mods in Stepoff.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
    /// Optional TeamSpeak 3 address (`ts3server://...`) for Stepoff auto-connect & `.stepoff` bundles.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teamspeak_url: String,
}

impl Default for ServerEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: default_arma_port(),
            password: String::new(),
            event: String::new(),
            teamspeak_url: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoAuth {
    /// `"basic"` or `"bearer"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl RepoAuth {
    pub fn is_empty(&self) -> bool {
        self.kind.trim().is_empty()
            || (self.username.trim().is_empty()
                && self.password.trim().is_empty()
                && self.token.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchOptions {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_params: Vec<String>,
    #[serde(default)]
    pub enable_ht: bool,
    #[serde(default)]
    pub huge_pages: bool,
    #[serde(default)]
    pub file_patching: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub malloc: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AddonGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoEvent {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Reusable addon group names included as required mods.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// Mandatory mod folders (always enabled).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    /// Optional mod folders auto-selected ON by default when this event is chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional_default_on: Vec<String>,
    /// Opt-in optional mod folders (unchecked by default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<RepoAuth>,
    /// When true, omits `auth` from hosted `.stepoff-repo/autoconfig.json` while keeping it
    /// in manually exported `.sorepo` files.
    #[serde(default)]
    pub strip_auth_on_publish: bool,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_event: String,
    #[serde(default)]
    pub launch_options: LaunchOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ServerEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_local: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addon_groups: Vec<AddonGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<RepoEvent>,
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            base_url: String::new(),
            mirrors: Vec::new(),
            auth: None,
            strip_auth_on_publish: false,
            max_connections: default_max_connections(),
            default_event: String::new(),
            launch_options: LaunchOptions::default(),
            servers: Vec::new(),
            extra_local: Vec::new(),
            addon_groups: Vec::new(),
            events: Vec::new(),
        }
    }
}

impl RepoConfig {
    /// Resolves all mods for `event_name` in deterministic order:
    /// addon groups first, then explicit required mods, and optionally `optional_default_on` mods.
    pub fn resolve_event_mods(&self, event_name: &str, include_default_on: bool) -> Vec<String> {
        let Some(event) = self
            .events
            .iter()
            .find(|ev| ev.name.eq_ignore_ascii_case(event_name))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut push_unique = |name: &str| {
            if !name.is_empty()
                && !out
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(name))
            {
                out.push(name.to_owned());
            }
        };
        for group_name in &event.groups {
            if let Some(group) = self
                .addon_groups
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(group_name))
            {
                for m in &group.mods {
                    push_unique(m);
                }
            }
        }
        for m in &event.required {
            push_unique(m);
        }
        if include_default_on {
            for m in &event.optional_default_on {
                push_unique(m);
            }
        }
        out
    }

    /// Groups, servers and events that something still refers to but that no longer exist.
    /// Resolving an event skips these, so players would silently miss mods.
    pub fn problems(&self) -> Vec<String> {
        let mut found = Vec::new();
        let has_event = |name: &str| {
            self.events
                .iter()
                .any(|event| event.name.eq_ignore_ascii_case(name))
        };
        for event in &self.events {
            for group in &event.groups {
                if !self
                    .addon_groups
                    .iter()
                    .any(|other| other.name.eq_ignore_ascii_case(group))
                {
                    found.push(format!(
                        "Event '{}' uses the group '{group}', which does not exist",
                        event.name
                    ));
                }
            }
            if !event.server.is_empty()
                && !self
                    .servers
                    .iter()
                    .any(|server| server.name.eq_ignore_ascii_case(&event.server))
            {
                found.push(format!(
                    "Event '{}' points to the server '{}', which does not exist",
                    event.name, event.server
                ));
            }
        }
        for server in &self.servers {
            if !server.event.is_empty() && !has_event(&server.event) {
                found.push(format!(
                    "Server '{}' points to the event '{}', which does not exist",
                    server.name, server.event
                ));
            }
        }
        if !self.default_event.trim().is_empty() && !has_event(self.default_event.trim()) {
            found.push(format!(
                "The default event '{}' does not exist",
                self.default_event.trim()
            ));
        }
        found
    }
}

/// A managed Arma 3 Dedicated Server profile (regular `-mod=` + server-only `-serverMod=`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerProfile {
    pub name: String,
    /// Optional override for `paths.server_exe`.
    #[serde(default)]
    pub executable: PathBuf,
    #[serde(default = "default_arma_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile_name: String,
    #[serde(default)]
    pub profiles_dir: PathBuf,
    #[serde(default)]
    pub config_file: PathBuf,
    #[serde(default)]
    pub basic_cfg: PathBuf,
    /// Optional repository + event to automatically build `-mod=` from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repository: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
    #[serde(default)]
    pub include_default_optionals: bool,
    /// Additional regular `-mod=` paths (relative to repo/output or absolute).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_mods: Vec<String>,
    /// Dedicated server-only `-serverMod=` paths (relative to output/sources/workshop or absolute).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_mods: Vec<String>,
    #[serde(default)]
    pub auto_init: bool,
    #[serde(default = "yes")]
    pub enable_ht: bool,
    #[serde(default)]
    pub huge_pages: bool,
    #[serde(default)]
    pub file_patching: bool,
    #[serde(default)]
    pub load_mission_to_memory: bool,
    #[serde(default)]
    pub limit_fps: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_args: String,
    #[serde(default)]
    pub auto_restart: bool,
    /// Number of Headless Clients (0..=6) spawned alongside this server with the same `-mod=`
    /// and never `-serverMod=`.
    #[serde(default)]
    pub headless_clients: u8,
    /// Optional server password passed to Headless Clients (`-password=...`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hc_password: String,
    /// Optional extra CLI parameters for Headless Clients.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hc_extra_args: String,
    /// BattlEye RCon UDP port (`0` = auto `port + 4`).
    #[serde(default)]
    pub rcon_port: u16,
    /// Optional BattlEye RCon password for graceful `#shutdown`, broadcasts, and player queries.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rcon_password: String,
}

impl Default for ServerProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            executable: PathBuf::new(),
            port: default_arma_port(),
            profile_name: String::new(),
            profiles_dir: PathBuf::new(),
            config_file: PathBuf::new(),
            basic_cfg: PathBuf::new(),
            repository: String::new(),
            event: String::new(),
            include_default_optionals: false,
            extra_mods: Vec::new(),
            server_mods: Vec::new(),
            auto_init: false,
            enable_ht: true,
            huge_pages: false,
            file_patching: false,
            load_mission_to_memory: false,
            limit_fps: 0,
            extra_args: String::new(),
            auto_restart: false,
            headless_clients: 0,
            hc_password: String::new(),
            hc_extra_args: String::new(),
            rcon_port: 0,
            rcon_password: String::new(),
        }
    }
}

impl Mod {
    pub fn workshop_id(&self) -> Option<&str> {
        workshop_id(&self.source)
    }
}

impl Output {
    pub fn active(&self) -> impl Iterator<Item = &Mod> {
        self.mods.iter().filter(|item| item.enabled)
    }

    /// What a build replaces, relative to `paths.output`. Merged mods only own `Addons`,
    /// so a `mod.cpp` or `keys` folder beside it survives, as it did with the scripts.
    pub fn unit(&self) -> PathBuf {
        let folder = PathBuf::from(&self.folder);
        if self
            .mods
            .iter()
            .all(|item| item.into.is_empty() && item.copy != Copy::Mod)
        {
            folder.join("Addons")
        } else {
            folder
        }
    }
}

pub fn workshop_id(source: &str) -> Option<&str> {
    let first = source.split(['\\', '/']).next()?;
    (first.len() > 5 && first.bytes().all(|byte| byte.is_ascii_digit())).then_some(first)
}

/// Joins a portable relative path (which may use `/` or `\`) onto `base`.
pub fn join_rel(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for segment in relative.split(['\\', '/']).filter(|part| !part.is_empty()) {
        path.push(segment);
    }
    path
}

fn plain(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with(['\\', '/'])
        || path.ends_with(['\\', '/'])
        || path.contains([':', '\0'])
    {
        return false;
    }
    let mut count = 0;
    for segment in path.split(['\\', '/']) {
        if segment.is_empty() || segment == "." || segment == ".." {
            return false;
        }
        count += 1;
    }
    count > 0
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn single_name(name: &str) -> bool {
    plain(name) && !name.contains(['\\', '/'])
}

impl Config {
    pub fn source(&self, source: &str) -> PathBuf {
        match workshop_id(source) {
            Some(_) => join_rel(&self.paths.workshop, source),
            None => join_rel(&self.paths.sources, source),
        }
    }

    pub fn link_target(&self, link: &Link) -> PathBuf {
        match workshop_id(&link.target) {
            Some(_) => join_rel(&self.paths.workshop, &link.target),
            None => join_rel(&self.paths.output, &link.target),
        }
    }

    /// Target root directory for `output`: `paths.server_mods` when `server_only` is set,
    /// otherwise `paths.output`.
    pub fn output_root(&self, output: &Output) -> &Path {
        if output.server_only {
            &self.paths.server_mods
        } else {
            &self.paths.output
        }
    }

    /// True when an external signer executable is configured; false uses the built-in BI v3 signer.
    pub fn has_external_signer(&self) -> bool {
        !self.paths.signer.as_os_str().is_empty()
    }

    pub fn repo_config(&self, name: &str) -> RepoConfig {
        self.repos
            .iter()
            .find(|repo| repo.name.eq_ignore_ascii_case(name))
            .cloned()
            .unwrap_or_else(|| RepoConfig {
                name: name.to_owned(),
                ..Default::default()
            })
    }

    pub fn repo_config_mut(&mut self, name: &str) -> &mut RepoConfig {
        if let Some(pos) = self
            .repos
            .iter()
            .position(|repo| repo.name.eq_ignore_ascii_case(name))
        {
            return &mut self.repos[pos];
        }
        self.repos.push(RepoConfig {
            name: name.to_owned(),
            ..Default::default()
        });
        self.repos.last_mut().expect("just pushed")
    }

    /// Renames an addon group and every event entry that uses it.
    pub fn rename_group(&mut self, repo: &str, index: usize, name: &str) -> Result<(), String> {
        let entry = self.repo_config_mut(repo);
        let others = entry.addon_groups.iter().enumerate();
        if others
            .filter(|(at, _)| *at != index)
            .any(|(_, group)| group.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("There is already a group named {name}"));
        }
        let Some(group) = entry.addon_groups.get_mut(index) else {
            return Ok(());
        };
        let old = std::mem::replace(&mut group.name, name.to_owned());
        for used in entry.events.iter_mut().flat_map(|ev| &mut ev.groups) {
            if used.eq_ignore_ascii_case(&old) {
                *used = name.to_owned();
            }
        }
        Ok(())
    }

    /// Renames an event, along with the default event, favorite servers and server profiles
    /// that refer to it.
    pub fn rename_event(&mut self, repo: &str, index: usize, name: &str) -> Result<(), String> {
        let entry = self.repo_config_mut(repo);
        let others = entry.events.iter().enumerate();
        if others
            .filter(|(at, _)| *at != index)
            .any(|(_, event)| event.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("There is already an event named {name}"));
        }
        let Some(event) = entry.events.get_mut(index) else {
            return Ok(());
        };
        let old = std::mem::replace(&mut event.name, name.to_owned());
        if entry.default_event.eq_ignore_ascii_case(&old) {
            entry.default_event = name.to_owned();
        }
        for server in &mut entry.servers {
            if server.event.eq_ignore_ascii_case(&old) {
                server.event = name.to_owned();
            }
        }
        for profile in &mut self.servers {
            if profile.repository.eq_ignore_ascii_case(repo)
                && profile.event.eq_ignore_ascii_case(&old)
            {
                profile.event = name.to_owned();
            }
        }
        Ok(())
    }

    /// Removes an addon group and every reference to it.
    pub fn remove_group(&mut self, repo: &str, index: usize) {
        let entry = self.repo_config_mut(repo);
        if index < entry.addon_groups.len() {
            let gone = entry.addon_groups.remove(index).name;
            for event in &mut entry.events {
                event
                    .groups
                    .retain(|used| !used.eq_ignore_ascii_case(&gone));
            }
        }
    }

    /// Removes an event. Server profiles keep their reference, so their preflight reports it
    /// and they never start without the mods they had.
    pub fn remove_event(&mut self, repo: &str, index: usize) {
        let entry = self.repo_config_mut(repo);
        if index < entry.events.len() {
            let gone = entry.events.remove(index).name;
            if entry.default_event.eq_ignore_ascii_case(&gone) {
                entry.default_event.clear();
            }
            for server in &mut entry.servers {
                if server.event.eq_ignore_ascii_case(&gone) {
                    server.event.clear();
                }
            }
        }
    }

    /// Copies a modset. Output folders must be unique, so the copies get a suffix.
    pub fn duplicate_modset(&mut self, index: usize) -> Option<usize> {
        let mut copy = self.modsets.get(index)?.clone();
        let taken = |suffix: &str| {
            let modset = &self.modsets[index];
            self.modsets.iter().any(|other| {
                other
                    .name
                    .eq_ignore_ascii_case(&format!("{}{suffix}", modset.name))
                    || other.outputs.iter().any(|output| {
                        modset.outputs.iter().any(|own| {
                            output
                                .folder
                                .eq_ignore_ascii_case(&format!("{}{suffix}", own.folder))
                        })
                    })
            })
        };
        let suffix = std::iter::once("_Copy".to_owned())
            .chain((2..).map(|number| format!("_Copy{number}")))
            .find(|suffix| !taken(suffix))?;
        copy.name += &suffix;
        for output in &mut copy.outputs {
            output.folder += &suffix;
        }
        self.modsets.insert(index + 1, copy);
        Some(index + 1)
    }

    /// Refuses anything that could make a build write or delete outside its own folders.
    pub fn validate(&self) -> Result<(), String> {
        let output = &self.paths.output;
        if !output.is_absolute() || output.components().count() < 3 {
            return Err("The modset output must be a folder, not a drive".into());
        }
        for other in [&self.paths.workshop, &self.paths.sources] {
            if output.starts_with(other) || other.starts_with(output) {
                return Err(format!("The modset output overlaps {}", other.display()));
            }
        }
        let has_server_only_output = self
            .modsets
            .iter()
            .flat_map(|m| &m.outputs)
            .any(|o| o.server_only);
        let server_mods = &self.paths.server_mods;
        if has_server_only_output || !server_mods.as_os_str().is_empty() {
            if !server_mods.is_absolute() || server_mods.components().count() < 3 {
                return Err(
                    "The server-only mods folder must be a full folder path, not a drive".into(),
                );
            }
            for other in [
                &self.paths.workshop,
                &self.paths.sources,
                &self.paths.output,
                &self.paths.repos,
            ] {
                if !other.as_os_str().is_empty()
                    && (server_mods.starts_with(other) || other.starts_with(server_mods))
                {
                    return Err(format!(
                        "The server-only mods folder must not overlap {}",
                        other.display()
                    ));
                }
            }
        }
        let mut names = Vec::new();
        let mut folders = Vec::new();
        for modset in &self.modsets {
            if !single_name(&modset.name) {
                return Err(format!("'{}' can't be used as a modset name", modset.name));
            }
            if names.contains(&modset.name.to_lowercase()) {
                return Err(format!("There are two modsets named {}", modset.name));
            }
            names.push(modset.name.to_lowercase());
            for output in &modset.outputs {
                let folder = &output.folder;
                if !single_name(folder) || folder.starts_with('.') {
                    return Err(format!("'{folder}' can't be used as an output folder"));
                }
                if folders.contains(&folder.to_lowercase()) {
                    return Err(format!("Two outputs write to {folder}"));
                }
                folders.push(folder.to_lowercase());
                for item in &output.mods {
                    if !plain(&item.source) || !(item.into.is_empty() || plain(&item.into)) {
                        return Err(format!("{} has an invalid path", item.name));
                    }
                }
            }
        }
        for link in &self.links {
            if !single_name(&link.name) || !plain(&link.target) {
                return Err(format!("Link '{}' has an invalid path", link.name));
            }
        }
        let mut repo_names = Vec::new();
        for repo in &self.repos {
            if !single_name(&repo.name) {
                return Err(format!(
                    "'{}' can't be used as a repository name",
                    repo.name
                ));
            }
            if repo_names.contains(&repo.name.to_lowercase()) {
                return Err(format!(
                    "There are two repository configs named {}",
                    repo.name
                ));
            }
            repo_names.push(repo.name.to_lowercase());
            for extra in &repo.extra_local {
                if !plain(extra) {
                    return Err(format!(
                        "Repository '{}' has an invalid extra local path '{}'",
                        repo.name, extra
                    ));
                }
            }
        }
        let mut server_names = Vec::new();
        for server in &self.servers {
            if server.name.trim().is_empty() {
                return Err("A server profile needs a name".into());
            }
            let lower = server.name.trim().to_lowercase();
            if server_names.contains(&lower) {
                return Err(format!(
                    "There are two server profiles named {}",
                    server.name
                ));
            }
            server_names.push(lower);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub modset: String,
    /// Unix seconds.
    pub at: i64,
    pub result: Outcome,
    pub detail: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Outcome {
    Built,
    Stopped,
    Restored,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Modset name to each built mod's key and the source stamp it was built from.
    pub built: BTreeMap<String, BTreeMap<String, String>>,
    /// Newest first.
    pub history: Vec<Record>,
    /// Every output folder ever built, so ones that left the config can be found on disk.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub owned: BTreeSet<Owned>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Owned {
    pub folder: String,
    pub server_only: bool,
}

impl State {
    /// Output folders named by the keys of built mods.
    fn claim(&mut self, modset: &str) {
        for key in self.built.get(modset).into_iter().flat_map(|b| b.keys()) {
            let mut parts = key.split('|');
            if let (Some(folder), Some(server_only)) = (parts.next(), parts.next()) {
                self.owned.insert(Owned {
                    folder: folder.to_owned(),
                    server_only: server_only == "true",
                });
            }
        }
    }

    /// Stores what a build of `modset` (or `only` one of its folders) was made from.
    pub fn built(&mut self, modset: &str, only: Option<&str>, stamps: BTreeMap<String, String>) {
        self.claim(modset);
        let known = self.built.entry(modset.to_owned()).or_default();
        match only {
            Some(folder) => {
                let prefix = format!("{folder}|");
                known.retain(|key, _| !key.starts_with(&prefix));
            }
            None => known.clear(),
        }
        known.extend(stamps);
        self.claim(modset);
    }

    /// Forgets the stamps of `modset`, whose live folders are now an older build.
    pub fn restored(&mut self, modset: &str) {
        self.claim(modset);
        self.built.remove(modset);
    }

    pub fn record(&mut self, modset: &str, at: i64, result: Outcome, detail: String) {
        let record = Record {
            modset: modset.to_owned(),
            at,
            result,
            detail,
        };
        self.history.insert(0, record);
        self.history.truncate(100);
    }

    /// `owned`, plus folders in `built` that a version without `owned` wrote.
    pub fn all_owned(&self) -> BTreeSet<Owned> {
        let mut all = self.clone();
        for modset in self.built.keys() {
            all.claim(modset);
        }
        all.owned
    }
}

/// Platform config folder:
/// - Windows: `%LOCALAPPDATA%\stepon`
/// - macOS: `~/Library/Application Support/stepon`
/// - Linux: `$XDG_CONFIG_HOME/stepon` or `~/.config/stepon`
pub fn folder() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".config"))
        });
    let root = base.unwrap_or_else(std::env::temp_dir);
    root.join("stepon")
}

fn read<T: DeserializeOwned>(
    path: &Path,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<Option<T>, String> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text)
            .map(Some)
            .map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Creates or truncates a file only the current user can read: these hold passwords.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    // `mode` only applies to new files.
    restrict(path);
    file.write_all(bytes)?;
    file.sync_all()
}

fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path).is_ok_and(|info| info.permissions().mode() & 0o077 != 0) {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Writes next to the file first, so a crash never leaves half a config.
pub(crate) fn write(path: &Path, text: String) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    fs::create_dir_all(path.parent().expect("file in a folder"))
        .and_then(|()| write_private(&temporary, text.as_bytes()))
        .and_then(|()| fs::rename(&temporary, path))
        .map_err(|error| format!("Could not save {}: {error}", path.display()))
}

/// Without a config file yet, this finds the usual folders and has no mods.
pub fn load(folder: &Path) -> Result<Config, String> {
    let parse = |text: &str| toml::from_str(text).map_err(|error| error.to_string());
    // Versions before 0.2 left it readable for every user on the machine.
    restrict(&folder.join("config.toml"));
    Ok(read(&folder.join("config.toml"), parse)?
        .unwrap_or_else(|| crate::setup::discover(&folder.join("workspace"))))
}

pub fn save(folder: &Path, config: &Config) -> Result<(), String> {
    config.validate()?;
    let text = toml::to_string_pretty(config).map_err(|error| error.to_string())?;
    write(&folder.join("config.toml"), text)
}

pub fn load_state(folder: &Path) -> Result<State, String> {
    let parse = |text: &str| serde_json::from_str(text).map_err(|error| error.to_string());
    Ok(read(&folder.join("state.json"), parse)?.unwrap_or_default())
}

/// Changes `state.json` as it is on disk now. The window and scheduled command line runs both
/// write it, so saving a copy read earlier would drop the other one's builds.
pub fn update_state(folder: &Path, change: impl FnOnce(&mut State)) -> Result<State, String> {
    use fs2::FileExt;
    let lock = fs::create_dir_all(folder)
        .and_then(|()| {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(folder.join(".stepon.state.lock"))
        })
        .map_err(|error| format!("Could not open the state lock: {error}"))?;
    lock.lock_exclusive()
        .map_err(|error| format!("Could not lock state.json: {error}"))?;
    let result = load_state(folder).and_then(|mut state| {
        change(&mut state);
        save_state(folder, &state).map(|()| state)
    });
    let _ = FileExt::unlock(&lock);
    result
}

pub fn save_state(folder: &Path, state: &State) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
    write(&folder.join("state.json"), text)
}
