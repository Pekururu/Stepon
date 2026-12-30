//! Everything between "mods changed" and "players can sync", as one job: update, build, swap,
//! link, sync keys and publish. All builds go live together, right before publishing, so players
//! hardly ever meet files that the published manifest doesn't know yet.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use chrono::Local;

use crate::{
    arma_server::ServerManager,
    config::{self, Config, Link, Modset, Outcome},
    engine::{self, Leftover, Progress},
    repo::{self, Prehashed, Published, RepoProgress},
    server,
    steamcmd::{self, SteamProgress},
};

pub const STEPS: [&str; 6] = [
    "Update Workshop mods",
    "Copy and sign",
    "Hash for players",
    "Swap into place",
    "Links and server keys",
    "Publish",
];

#[derive(Clone, Default)]
pub struct Request {
    pub repository: String,
    pub modsets: Vec<String>,
    /// Workshop items to update through SteamCMD first.
    pub update: Vec<String>,
    pub skip_missing: bool,
    /// Old folders the user agreed to take out of use.
    pub retire: Vec<Leftover>,
    /// Link every public folder of `modsets`.
    pub link: bool,
    /// Folders to put into the repository, or take out of it, right before publishing.
    pub add: Vec<Link>,
    pub remove: Vec<Link>,
    pub sync_keys: bool,
    pub note: String,
}

#[derive(Default)]
pub struct Done {
    pub built: Vec<(String, String)>,
    /// Links to add to the config.
    pub links: Vec<Link>,
    pub keys: usize,
    pub retired: usize,
    pub published: Option<Published>,
    /// Why it stopped. The fields above still say what had been finished by then.
    pub error: Option<String>,
}

pub fn run(
    config: &Config,
    folder: &Path,
    request: &Request,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Sync),
) -> Done {
    let mut done = Done::default();
    if let Err(error) = steps(config, folder, request, cancel, report, &mut done) {
        done.error = Some(error);
    }
    done
}

/// Fails when a running server uses a folder that is about to change.
pub fn check_servers(
    servers: &ServerManager,
    config: &Config,
    modsets: &[&Modset],
    retire: &[Leftover],
) -> Result<(), String> {
    for modset in modsets {
        let users = servers.conflicts_with_modset(config, modset, None);
        if !users.is_empty() {
            return Err(format!(
                "Stop running server(s) before building {}: {}",
                modset.name,
                users.join(", ")
            ));
        }
    }
    let paths: Vec<PathBuf> = retire.iter().map(|item| item.path.clone()).collect();
    let users = servers.users_of(&paths);
    if users.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Stop running server(s) before removing old folders: {}",
            users.join(", ")
        ))
    }
}

fn steps(
    config: &Config,
    folder: &Path,
    request: &Request,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Sync),
    done: &mut Done,
) -> Result<(), String> {
    let log = |line: String| report(Progress::Log(line));
    let modsets = request
        .modsets
        .iter()
        .map(|name| {
            let mut all = config.modsets.iter();
            all.find(|modset| modset.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("Modset '{name}' was not found"))
        })
        .collect::<Result<Vec<&Modset>, _>>()?;
    let names: Vec<String> = modsets.iter().map(|modset| modset.name.clone()).collect();
    let servers_ok = || {
        check_servers(
            &ServerManager::open(folder),
            config,
            &modsets,
            &request.retire,
        )
    };
    servers_ok()?;
    // Problems with links should surface before hours of copying, not after.
    if request.link {
        server::public_links(config, &request.repository, &names)?;
    }
    for link in &request.add {
        check_link(config, &request.repository, link)?;
        let built = modsets
            .iter()
            .flat_map(|modset| &modset.outputs)
            .any(|output| output.folder == link.target);
        if !built && !config.link_target(link).is_dir() {
            return Err(format!("{} doesn't exist yet. Build it first", link.name));
        }
    }
    // Retiring old folders or removing links may be what clears these up.
    if request.retire.is_empty() && request.remove.is_empty() {
        let private = repo::private_entries(config, &config.paths.repos.join(&request.repository));
        if !private.is_empty() {
            return Err(private.join("; "));
        }
    }

    if !request.update.is_empty() {
        report(Progress::Step(0));
        steamcmd::update_workshop(
            config,
            &request.update,
            cancel,
            &|progress| match progress {
                SteamProgress::At(now, total) => report(Progress::At(now, total)),
                SteamProgress::Log(line) => report(Progress::Log(line)),
            },
        )?;
    }

    if !modsets.is_empty() {
        let _locks = engine::lock_outputs(config, &modsets)?;
        let mut prehashed = Prehashed::default();
        // One group means all builds go live in the same moment.
        let groups: Vec<Vec<&Modset>> =
            if fits(config, &modsets)? {
                vec![modsets.clone()]
            } else {
                log("space   not enough to prepare every modset at once, so they go live one by one"
                .into());
                modsets.iter().map(|modset| vec![*modset]).collect()
            };
        for group in groups {
            report(Progress::Step(1));
            let mut staged = Vec::new();
            for modset in &group {
                log(format!("build   {}", modset.name));
                let progress = |progress| {
                    if !matches!(progress, Progress::Step(_)) {
                        report(progress);
                    }
                };
                staged.push(
                    engine::stage(
                        config,
                        modset,
                        None,
                        request.skip_missing,
                        cancel,
                        &progress,
                    )
                    .map_err(|error| format!("{}: {error}", modset.name))?,
                );
            }
            report(Progress::Step(2));
            let files: Vec<_> = staged
                .iter()
                .flat_map(|build| build.new_files())
                .filter(|(_, live)| live.starts_with(&config.paths.output))
                .collect();
            log(format!("hash    {} new or changed files", files.len()));
            let hashed = repo::prehash(&files, cancel, &|now, total| {
                report(Progress::At(now, total))
            })?;
            servers_ok()?;
            report(Progress::Step(3));
            let built = engine::commit(config, staged, &|progress| {
                if let Progress::Log(line) = progress {
                    report(Progress::Log(line));
                }
            })?;
            prehashed.extend(hashed.now_live());
            let mut details = Vec::new();
            for (name, built) in &built {
                details.push((name.clone(), built.detail()));
            }
            done.built.extend(details.iter().cloned());
            config::update_state(folder, |state| {
                for ((name, built), (_, detail)) in built.into_iter().zip(details) {
                    state.built(&name, None, built.stamps);
                    state.record(&name, Local::now().timestamp(), Outcome::Built, detail);
                }
            })?;
        }
        // From here on it only takes seconds, and stopping would leave players without a
        // manifest for the new files. So this can no longer be cancelled.
        finish(
            config, folder, request, &names, &prehashed, &log, report, done,
        )
    } else {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let prehashed = Prehashed::default();
        finish(
            config, folder, request, &names, &prehashed, &log, report, done,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(
    config: &Config,
    folder: &Path,
    request: &Request,
    names: &[String],
    prehashed: &Prehashed,
    log: &dyn Fn(String),
    report: &(dyn Fn(Progress) + Sync),
    done: &mut Done,
) -> Result<(), String> {
    report(Progress::Step(4));
    if !request.retire.is_empty() {
        let state = config::load_state(folder)?;
        done.retired = engine::retire(config, &state, &request.retire)?;
        log(format!("remove  {} old folders", done.retired));
    }
    if request.link {
        let links = server::public_links(config, &request.repository, names)?;
        server::create_public_links(config, &request.repository, &links)?;
        log(format!("link    {} folders", links.len()));
        done.links = links;
    }
    for link in &request.remove {
        server::unlink(config, &request.repository, link)?;
        log(format!("remove  {}", link.name));
    }
    for link in &request.add {
        // The folder may only exist since the build.
        check_link(config, &request.repository, link)?;
        server::link(config, &request.repository, link)?;
        log(format!("add     {}", link.name));
        done.links.push(link.clone());
    }
    if request.sync_keys {
        let keys = server::keys(config)?;
        done.keys = server::install_keys(config, &keys, &key_backup(folder))?;
        log(format!("keys    {} installed or updated", done.keys));
    }
    report(Progress::Step(5));
    let published = repo::publish_with(
        config,
        &request.repository,
        &request.note,
        prehashed,
        &AtomicBool::new(false),
        &|progress| match progress {
            RepoProgress::At(now, total) => report(Progress::At(now, total)),
            RepoProgress::Log(line) => report(Progress::Log(line)),
        },
    )?;
    done.published = Some(published);
    Ok(())
}

/// Refuses links that would publish server files or hide something that is already there.
fn check_link(config: &Config, repository: &str, link: &Link) -> Result<(), String> {
    let private = config
        .modsets
        .iter()
        .flat_map(|modset| &modset.outputs)
        .any(|output| output.server_only && output.folder.eq_ignore_ascii_case(&link.target))
        || !config.paths.server_mods.as_os_str().is_empty()
            && config
                .paths
                .server_mods
                .canonicalize()
                .is_ok_and(|private| {
                    let target = config.link_target(link).canonicalize();
                    target.is_ok_and(|target| target.starts_with(private))
                });
    if private {
        return Err(format!(
            "{} is a Server-Only folder and can't be published",
            link.name
        ));
    }
    let taken = config
        .links
        .iter()
        .any(|known| known.name.eq_ignore_ascii_case(&link.name) && known.target != link.target);
    if taken || server::link_state(config, repository, link) == server::LinkState::Real {
        return Err(format!(
            "{repository} already has another {}. Rename or remove that one first",
            link.name
        ));
    }
    Ok(())
}

fn fits(config: &Config, modsets: &[&Modset]) -> Result<bool, String> {
    if modsets.len() < 2 {
        return Ok(true);
    }
    let mut need: BTreeMap<PathBuf, u64> = BTreeMap::new();
    for modset in modsets {
        for (root, bytes) in engine::plan(config, modset, None)?.staging_need() {
            *need.entry(root).or_insert(0) += bytes;
        }
    }
    Ok(need
        .iter()
        .all(|(root, bytes)| fs2::available_space(root).is_ok_and(|free| free >= *bytes)))
}

pub fn key_backup(folder: &Path) -> PathBuf {
    folder
        .join("replaced-keys")
        .join(Local::now().format("%Y-%m-%d %H%M%S").to_string())
}
