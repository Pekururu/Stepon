//! Headless CLI mode for scheduled builds, key syncing, and `.stepoff-repo/` publishing.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use chrono::Local;

use crate::{arma_server::ServerManager, config, depends, engine, release, repo, server, webhook};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliRequest {
    pub print_version: bool,
    pub print_help: bool,
    pub config_dir: Option<PathBuf>,
    pub build_modsets: Vec<String>,
    pub build_all: bool,
    pub skip_missing: bool,
    pub sync_keys: bool,
    pub publish_repos: Vec<String>,
    pub check_repos: Vec<String>,
    pub note: String,
    pub release: Option<String>,
    pub update_mods: bool,
    pub remove_leftovers: bool,
    pub error: Option<String>,
}

impl CliRequest {
    pub fn is_headless(&self) -> bool {
        self.print_version
            || self.print_help
            || self.error.is_some()
            || self.build_all
            || !self.build_modsets.is_empty()
            || self.sync_keys
            || self.release.is_some()
            || self.remove_leftovers
            || self.update_mods
            || !self.publish_repos.is_empty()
            || !self.check_repos.is_empty()
    }
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> CliRequest {
    let mut req = CliRequest::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy();
        match s.as_ref() {
            "-V" | "--version" => req.print_version = true,
            "-h" | "--help" => req.print_help = true,
            "--config-dir" => match iter.next() {
                Some(dir) => req.config_dir = Some(PathBuf::from(dir)),
                None => req.error = Some("--config-dir requires a folder path".into()),
            },
            "--build" => match iter.next() {
                Some(name) => req.build_modsets.push(name.to_string_lossy().into_owned()),
                None => req.error = Some("--build requires a modset name".into()),
            },
            "--build-all" => req.build_all = true,
            "--skip-missing" => req.skip_missing = true,
            "--sync-keys" => req.sync_keys = true,
            "--publish" => match iter.next() {
                Some(name) => req.publish_repos.push(name.to_string_lossy().into_owned()),
                None => req.error = Some("--publish requires a repository name".into()),
            },
            "--release" => match iter.next() {
                Some(name) => req.release = Some(name.to_string_lossy().into_owned()),
                None => req.error = Some("--release requires a repository name".into()),
            },
            "--update-mods" => req.update_mods = true,
            "--remove-leftovers" => req.remove_leftovers = true,
            "--check-repo" => match iter.next() {
                Some(name) => req.check_repos.push(name.to_string_lossy().into_owned()),
                None => req.error = Some("--check-repo requires a repository name".into()),
            },
            "--note" => match iter.next() {
                Some(note) => req.note = note.to_string_lossy().into_owned(),
                None => req.error = Some("--note requires a message".into()),
            },
            other => {
                req.error = Some(format!("Unknown argument: {other}"));
                break;
            }
        }
    }
    req
}

pub fn help_text() -> String {
    format!(
        "Stepon {} — Arma 3 modset builder, Stepoff repo publisher & server manager\n\n\
         Usage:\n  stepon [OPTIONS]\n\n\
         Options:\n  \
           --config-dir <DIR>    Override config folder\n  \
           --build <MODSET>      Build and sign a modset (repeatable)\n  \
           --build-all           Build and sign all modsets\n  \
           --skip-missing        Skip missing sources instead of stopping\n  \
           --sync-keys           Install missing/outdated server keys\n  \
           --release <REPO>      Build the chosen modsets, link their public folders into\n  \
                                 <REPO>, sync keys and publish, going live all at once\n  \
           --update-mods         With --release: update the modsets' Workshop mods first\n  \
           --remove-leftovers    Move folders no modset builds any more to the backups\n  \
           --publish <REPO>      Publish <REPO>/.stepoff-repo/ (repeatable)\n  \
           --note <TEXT>         Release note for --publish\n  \
           --check-repo <REPO>   Verify <REPO>/.stepoff-repo/ integrity & signature\n  \
           -V, --version         Print version and exit\n  \
           -h, --help            Print this help message\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// Executes headless CLI commands in order: build -> sync keys -> publish -> check.
pub fn run(req: &CliRequest) -> Result<Vec<String>, String> {
    if let Some(error) = &req.error {
        return Err(error.clone());
    }
    let folder = req.config_dir.clone().unwrap_or_else(config::folder);
    let cfg = config::load(&folder)?;
    if req.update_mods && req.release.is_none() {
        return Err("--update-mods needs --release".into());
    }
    let cancel = AtomicBool::new(false);
    let mut summary = Vec::new();

    let targets: Vec<String> = if req.build_all {
        cfg.modsets.iter().map(|m| m.name.clone()).collect()
    } else {
        req.build_modsets.clone()
    };

    if let Some(repository) = &req.release {
        release_repo(req, &cfg, &folder, repository, targets, &mut summary)?;
    } else {
        for name in targets {
            build(req, &cfg, &folder, &name, &mut summary)?;
        }
    }

    let left = engine::leftovers(&cfg, &config::load_state(&folder)?);
    if req.remove_leftovers && !left.is_empty() {
        release::check_servers(&ServerManager::open(&folder), &cfg, &[], &left)?;
        let count = engine::retire(&cfg, &config::load_state(&folder)?, &left)?;
        summary.push(format!("Moved {count} old folder(s) to the backups"));
    } else {
        for item in &left {
            eprintln!(
                "WARNING: {} is still live, but no modset builds it (--remove-leftovers)",
                item.path.display()
            );
        }
    }

    if req.sync_keys {
        let keys = server::keys(&cfg)?;
        let backup = release::key_backup(&folder);
        let installed = server::install_keys(&cfg, &keys, &backup)?;
        summary.push(format!("Synced server keys: {installed} installed/updated"));
    }

    for repo_name in &req.publish_repos {
        let published = repo::publish(&cfg, repo_name, &req.note, &cancel, &|progress| {
            if let repo::RepoProgress::Log(line) = progress {
                eprintln!("[{repo_name}] {line}");
            }
        })?;
        report_published(&cfg, repo_name, &published, &mut summary);
    }

    for repo_name in &req.check_repos {
        let report = repo::check(&cfg, repo_name, true, &cancel, &|_| ())?;
        if !report.ok() {
            return Err(format!(
                "Check failed for {repo_name}: {}",
                report.issues.join("; ")
            ));
        }
        summary.push(format!(
            "Checked {repo_name}: rev {} OK ({} files)",
            report.revision, report.checked_files
        ));
    }

    Ok(summary)
}

fn report_published(
    cfg: &config::Config,
    repo_name: &str,
    published: &repo::Published,
    summary: &mut Vec<String>,
) {
    for warn in &published.warnings {
        eprintln!("[{repo_name}] WARNING: {warn}");
    }
    if published.unchanged {
        summary.push(format!(
            "{repo_name} has no changes: rev {} is still current",
            published.revision
        ));
        return;
    }
    if cfg.options.webhook_on_publish && !cfg.options.discord_webhook.trim().is_empty() {
        let info = repo::inspect(&cfg.paths.repos.join(repo_name));
        let payload = webhook::build_publish_payload(repo_name, published, info.changelogs.first());
        if let Err(err) = webhook::post_json(&cfg.options.discord_webhook, &payload) {
            eprintln!("[{repo_name}] webhook warning: {err}");
        }
    }
    summary.push(format!(
        "Published {repo_name}: rev {} ({} files, {} cached{})",
        published.revision,
        published.total_files,
        published.reused_files,
        if published.signed { ", signed" } else { "" }
    ));
}

fn build(
    req: &CliRequest,
    cfg: &config::Config,
    folder: &Path,
    name: &str,
    summary: &mut Vec<String>,
) -> Result<(), String> {
    let modset = cfg
        .modsets
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("Modset '{name}' was not found"))?;
    release::check_servers(&ServerManager::open(folder), cfg, &[modset], &[])?;
    let skip = req.skip_missing || !cfg.options.stop_on_missing;
    let built = engine::build(
        cfg,
        modset,
        None,
        skip,
        &AtomicBool::new(false),
        &|progress| {
            if let engine::Progress::Log(line) = progress {
                eprintln!("[{}] {line}", modset.name);
            }
        },
    )?;
    let detail = built.detail();
    summary.push(format!("Built {}: {detail}", modset.name));
    config::update_state(folder, |state| {
        state.built(&modset.name, None, built.stamps);
        let now = Local::now().timestamp();
        state.record(&modset.name, now, config::Outcome::Built, detail);
    })?;
    Ok(())
}

fn release_repo(
    req: &CliRequest,
    cfg: &config::Config,
    folder: &Path,
    repository: &str,
    modsets: Vec<String>,
    summary: &mut Vec<String>,
) -> Result<(), String> {
    let update = if req.update_mods {
        let chosen = cfg.modsets.iter().filter(|modset| {
            modsets
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&modset.name))
        });
        let ids: BTreeSet<String> = chosen.flat_map(depends::ids).collect();
        ids.into_iter().collect()
    } else {
        Vec::new()
    };
    let retire = if req.remove_leftovers {
        engine::leftovers(cfg, &config::load_state(folder)?)
    } else {
        Vec::new()
    };
    let request = release::Request {
        repository: repository.to_owned(),
        modsets,
        update,
        skip_missing: req.skip_missing || !cfg.options.stop_on_missing,
        retire,
        link: true,
        add: Vec::new(),
        remove: Vec::new(),
        sync_keys: true,
        note: req.note.clone(),
    };
    let done = release::run(
        cfg,
        folder,
        &request,
        &AtomicBool::new(false),
        &|progress| match progress {
            engine::Progress::Step(step) => eprintln!("== {}", release::STEPS[step]),
            engine::Progress::Log(line) => eprintln!("[{repository}] {line}"),
            engine::Progress::At(..) => {}
        },
    );
    for (name, detail) in &done.built {
        summary.push(format!("Built {name}: {detail}"));
    }
    if done.keys > 0 {
        summary.push(format!("Installed or updated {} server keys", done.keys));
    }
    if let Some(published) = &done.published {
        report_published(cfg, repository, published, summary);
    }
    let new: Vec<config::Link> = done
        .links
        .into_iter()
        .filter(|link| !cfg.links.iter().any(|known| known.name == link.name))
        .collect();
    if !new.is_empty() {
        // Read again: this may have taken an hour.
        let mut latest = config::load(folder)?;
        latest.links.extend(new);
        config::save(folder, &latest)?;
    }
    match done.error {
        Some(error) if summary.is_empty() => Err(error),
        Some(error) => Err(format!(
            "{error}. Finished before that: {}",
            summary.join("; ")
        )),
        None => Ok(()),
    }
}
