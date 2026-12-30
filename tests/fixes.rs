//! Regression tests for bugs that once lost, leaked or mixed up files.

use std::{
    fs,
    path::Path,
    sync::{Mutex, atomic::AtomicBool},
};

use stepon::{
    config::{
        self, AddonGroup, Config, Copy, Link, Mod, Modset, Output, RepoEvent, ServerEntry,
        ServerProfile, State,
    },
    depends, engine, preset, release, repo, server,
};

fn put(path: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn item(source: &str) -> Mod {
    Mod {
        name: format!("Mod {source}"),
        source: source.into(),
        copy: Copy::Pbos,
        into: String::new(),
        sign: false,
        group: String::new(),
        enabled: true,
        exclude: Vec::new(),
    }
}

fn output(folder: &str, source: &str, server_only: bool) -> Output {
    Output {
        folder: folder.into(),
        server_only,
        mods: vec![item(source)],
    }
}

fn blank() -> Config {
    let mut config = Config::default();
    config.modsets.clear();
    config.links.clear();
    config.repos.clear();
    config.servers.clear();
    config.paths.private_key = Default::default();
    config.paths.repo_key = Default::default();
    config
}

/// Two public folders, linked into the repository Main.
fn workspace(home: &Path) -> Config {
    let mut config = blank();
    let paths = &mut config.paths;
    paths.workshop = home.join("workshop");
    paths.sources = home.join("source");
    paths.repos = home.join("repos");
    paths.output = home.join("output");
    paths.server_mods = home.join("servermods");
    paths.server_keys = home.join("server/keys");
    paths.game_keys = home.join("game/keys");
    config.options.keep_previous = true;
    config.options.stop_on_missing = true;
    for id in ["1000001", "1000002"] {
        put(paths.workshop.join(format!("{id}/addons/{id}.pbo")), id);
        put(paths.workshop.join(format!("{id}/keys/{id}.bikey")), id);
    }
    for folder in [
        &paths.repos.join("Main"),
        &paths.server_keys,
        &paths.game_keys,
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    config.modsets = vec![Modset {
        name: "Set".into(),
        outputs: vec![
            output("@One", "1000001", false),
            output("@Two", "1000002", false),
        ],
    }];
    config.links = ["@One", "@Two"]
        .map(|name| Link {
            name: name.into(),
            target: name.into(),
        })
        .to_vec();
    config
}

fn build(config: &Config, state: &mut State) -> Result<(), String> {
    let modset = &config.modsets[0];
    let built = engine::build(
        config,
        modset,
        None,
        false,
        &AtomicBool::new(false),
        &|_| (),
    )?;
    state.built(&modset.name, None, built.stamps);
    Ok(())
}

fn publish(config: &Config) -> Result<repo::Published, String> {
    repo::publish(config, "Main", "", &AtomicBool::new(false), &|_| ())
}

fn manifest(config: &Config) -> String {
    fs::read_to_string(config.paths.repos.join("Main/.stepoff-repo/manifest.json")).unwrap()
}

#[test]
fn folders_nobody_builds_are_found_and_retired() {
    let home = tempfile::tempdir().unwrap();
    let mut config = workspace(home.path());
    let mut state = State::default();
    build(&config, &mut state).unwrap();
    for link in &config.links {
        server::link(&config, "Main", link).unwrap();
    }
    assert!(engine::leftovers(&config, &state).is_empty());

    // A folder that is off, and one that is gone from the config.
    config.modsets[0].outputs[0].mods[0].enabled = false;
    config.modsets[0].outputs.remove(1);
    let found = engine::leftovers(&config, &state);
    let names: Vec<&str> = found.iter().map(|item| item.folder.as_str()).collect();
    assert_eq!(names, ["@One", "@Two"]);
    assert_eq!(found[0].links, [config.paths.repos.join("Main/@One")]);

    // One is wanted again before the answer, so it has to stay.
    config.modsets[0].outputs[0].mods[0].enabled = true;
    assert_eq!(engine::retire(&config, &state, &found).unwrap(), 1);
    assert!(
        config
            .paths
            .output
            .join("@One/Addons/1000001.pbo")
            .is_file()
    );
    assert!(!config.paths.output.join("@Two").exists());
    assert!(fs::symlink_metadata(config.paths.repos.join("Main/@Two")).is_err());
    let backup = config.paths.output.join(".previous/.removed/@Two/Addons");
    assert!(backup.join("1000002.pbo").is_file());
    assert!(engine::leftovers(&config, &state).is_empty());
}

#[test]
fn server_only_folders_are_never_published() {
    let home = tempfile::tempdir().unwrap();
    let mut config = workspace(home.path());
    let mut state = State::default();
    build(&config, &mut state).unwrap();
    for link in &config.links {
        server::link(&config, "Main", link).unwrap();
    }
    publish(&config).unwrap();
    assert!(manifest(&config).contains("1000001.pbo"));

    config.modsets[0].outputs[0].server_only = true;
    build(&config, &mut state).unwrap();
    let error = publish(&config).unwrap_err();
    assert!(
        error.contains("@One") && error.contains("Server-Only"),
        "{error}"
    );
    let found = engine::leftovers(&config, &state);
    assert_eq!(engine::retire(&config, &state, &found).unwrap(), 1);
    publish(&config).unwrap();
    assert!(!manifest(&config).contains("1000001.pbo"));
    assert!(
        config
            .paths
            .server_mods
            .join("@One/Addons/1000001.pbo")
            .is_file()
    );

    // A link by any other name is caught as well.
    let target = config.paths.server_mods.join("@One");
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, config.paths.repos.join("Main/@Harmless")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, config.paths.repos.join("Main/@Harmless")).unwrap();
    assert!(publish(&config).unwrap_err().contains("@Harmless"));
}

#[test]
fn passwords_stay_private_and_unchanged_repos_keep_their_revision() {
    let home = tempfile::tempdir().unwrap();
    let mut config = workspace(home.path());
    put(config.paths.repos.join("Main/@A/addons/a.pbo"), "a");
    let entry = config.repo_config_mut("Main");
    entry.strip_auth_on_publish = true;
    entry.servers.push(ServerEntry {
        name: "S".into(),
        host: "example.org".into(),
        password: "hunter2".into(),
        ..Default::default()
    });
    let first = publish(&config).unwrap();
    for file in ["repo.json", "autoconfig.json"] {
        let path = config.paths.repos.join("Main/.stepoff-repo").join(file);
        assert!(
            !fs::read_to_string(path).unwrap().contains("hunter2"),
            "{file}"
        );
    }
    let export = home.path().join("main.sorepo");
    repo::export_sorepo(&config, "Main", &export).unwrap();
    assert!(fs::read_to_string(export).unwrap().contains("hunter2"));

    let again = publish(&config).unwrap();
    assert!(again.unchanged);
    assert_eq!(again.revision, first.revision);
    // Any difference, also outside the files, makes a new revision.
    config.repo_config_mut("Main").servers[0].host = "play.example.org".into();
    let changed = publish(&config).unwrap();
    assert!(!changed.unchanged);
    assert_eq!(changed.revision, first.revision + 1);
    fs::remove_file(
        config
            .paths
            .repos
            .join("Main/.stepoff-repo/manifest.json.gz"),
    )
    .unwrap();
    assert!(!publish(&config).unwrap().unchanged, "damage is repaired");
}

#[test]
fn renames_and_removals_reach_everything_that_refers_to_them() {
    let mut config = blank();
    let repo = config.repo_config_mut("Main");
    repo.default_event = "Op".into();
    repo.addon_groups.push(AddonGroup {
        name: "Core".into(),
        mods: vec!["@ace".into()],
        ..Default::default()
    });
    repo.events.push(RepoEvent {
        name: "Op".into(),
        groups: vec!["Core".into()],
        ..Default::default()
    });
    repo.servers.push(ServerEntry {
        name: "S".into(),
        event: "Op".into(),
        ..Default::default()
    });
    config.servers.push(ServerProfile {
        name: "Local".into(),
        repository: "Main".into(),
        event: "Op".into(),
        ..Default::default()
    });
    config.rename_group("Main", 0, "Framework").unwrap();
    config.rename_event("Main", 0, "Operation").unwrap();
    let repo = config.repo_config("Main");
    assert_eq!(repo.resolve_event_mods("Operation", true), ["@ace"]);
    assert_eq!(repo.default_event, "Operation");
    assert_eq!(repo.servers[0].event, "Operation");
    assert_eq!(config.servers[0].event, "Operation");
    assert!(repo.problems().is_empty());

    config.remove_group("Main", 0);
    config.remove_event("Main", 0);
    let repo = config.repo_config("Main");
    assert!(repo.default_event.is_empty() && repo.servers[0].event.is_empty());
    assert!(repo.problems().is_empty());
    // The profile must not quietly start without the mods it had.
    let plan = stepon::arma_server::build_launch_plan(&config, &config.servers[0]);
    let check = stepon::setup::check(&config, &config.servers[0], &plan, false);
    assert!(
        check.blockers.iter().any(|text| text.contains("Operation")),
        "{:?}",
        check.blockers
    );
}

#[test]
fn a_release_goes_live_and_public_in_one_run() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = workspace(home.path());
    config.links.clear();
    config::save(&folder, &config).unwrap();
    let request = release::Request {
        repository: "Main".into(),
        modsets: vec!["Set".into()],
        link: true,
        sync_keys: true,
        ..Default::default()
    };
    let log = Mutex::new(Vec::new());
    let run = |config: &Config, request: &release::Request| {
        release::run(config, &folder, request, &AtomicBool::new(false), &|step| {
            if let engine::Progress::Log(line) = step {
                log.lock().unwrap().push(line);
            }
        })
    };
    let done = run(&config, &request);
    assert_eq!(done.error, None);
    assert_eq!((done.built.len(), done.links.len(), done.keys), (1, 2, 2));
    assert_eq!(done.published.unwrap().revision, 1);
    assert!(manifest(&config).contains("1000002.pbo"));
    assert!(
        config::load_state(&folder)
            .unwrap()
            .built
            .contains_key("Set")
    );
    // Publishing used the hashes made before the swap, and they are right.
    let checked = repo::check(&config, "Main", true, &AtomicBool::new(false), &|_| ());
    assert!(checked.is_ok(), "{:?}", checked.err());

    // A missing mod stops everything before players can notice.
    put(
        config.paths.workshop.join("1000001/addons/1000001.pbo"),
        "newer",
    );
    fs::remove_dir_all(config.paths.workshop.join("1000002")).unwrap();
    let failed = run(&config, &request);
    assert!(failed.error.unwrap().contains("1000002"));
    assert!(failed.built.is_empty() && failed.published.is_none());
    let live = config.paths.output.join("@One/Addons/1000001.pbo");
    assert_eq!(fs::read_to_string(live).unwrap(), "1000001");

    // So does a folder that must not become public.
    config.modsets[0].outputs[1].server_only = true;
    let private = run(&config, &request);
    assert!(private.error.unwrap().contains("Server-Only"));
}

#[test]
fn a_release_changes_only_the_chosen_folders() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = workspace(home.path());
    config.links.clear();
    config::save(&folder, &config).unwrap();
    let link = |name: &str| config::Link {
        name: name.into(),
        target: name.into(),
    };
    let [first, second] = [0, 1].map(|at| config.modsets[0].outputs[at].folder.clone());
    let run = |config: &Config, request: &release::Request| {
        release::run(config, &folder, request, &AtomicBool::new(false), &|_| ())
    };
    let mut request = release::Request {
        repository: "Main".into(),
        add: vec![link(&first)],
        ..Default::default()
    };
    // A folder that was never built and won't be is refused up front.
    let early = run(&config, &request);
    assert!(early.error.unwrap().contains("Build it first"));

    request.modsets = vec!["Set".into()];
    let done = run(&config, &request);
    assert_eq!(done.error, None);
    let main = config.paths.repos.join("Main");
    assert!(main.join(&first).is_dir() && !main.join(&second).exists());
    assert_eq!(done.links.len(), 1);

    // Swapping folders without a build, as "Publish only" does.
    let swap = release::Request {
        repository: "Main".into(),
        add: vec![link(&second)],
        remove: vec![link(&first)],
        ..Default::default()
    };
    config.links = vec![link(&first), link(&second)];
    let done = run(&config, &swap);
    assert_eq!(done.error, None);
    assert_eq!(done.published.unwrap().revision, 2);
    assert!(!main.join(&first).exists() && main.join(&second).is_dir());
    assert!(config.paths.output.join(&first).is_dir());

    // Server files never become public, and real folders are never replaced.
    config.modsets[0].outputs[0].server_only = true;
    let private = release::Request {
        repository: "Main".into(),
        add: vec![link(&first)],
        ..Default::default()
    };
    assert!(
        run(&config, &private)
            .error
            .unwrap()
            .contains("Server-Only")
    );
    config.modsets[0].outputs[0].server_only = false;
    put(main.join(&first).join("addons/own.pbo"), "own");
    assert!(
        run(&config, &private)
            .error
            .unwrap()
            .contains("already has another")
    );
    assert!(main.join(&first).join("addons/own.pbo").is_file());
}

#[test]
fn the_preview_notices_events_and_settings() {
    let home = tempfile::tempdir().unwrap();
    let mut config = workspace(home.path());
    put(config.paths.repos.join("Main/@Here/addons/a.pbo"), "a");
    let quiet = AtomicBool::new(false);
    repo::publish(&config, "Main", "", &quiet, &|_| ()).unwrap();
    let diff = repo::preview_diff(&config, "Main").unwrap();
    assert!(!diff.has_changes(), "{diff:?}");
    config
        .repo_config_mut("Main")
        .events
        .push(config::RepoEvent {
            name: "Op".into(),
            ..Default::default()
        });
    let diff = repo::preview_diff(&config, "Main").unwrap();
    assert!(diff.events_changed && !diff.settings_changed);
    config.repo_config_mut("Main").base_url = "https://mods.example.org/Main".into();
    let diff = repo::preview_diff(&config, "Main").unwrap();
    assert!(diff.settings_changed);
    repo::publish(&config, "Main", "", &quiet, &|_| ()).unwrap();
    assert!(!repo::preview_diff(&config, "Main").unwrap().has_changes());
}

#[test]
fn reads_launcher_presets() {
    let html = r#"<?xml version="1.0"?><html><head>
        <meta name="arma:Type" content="preset" />
        <meta name="arma:PresetName" content="Friday &amp; Sunday" /></head><body>
        <table><tr data-type="ModContainer"><td data-type="DisplayName">CBA_A3</td>
        <td><a href="https://steamcommunity.com/sharedfiles/filedetails/?id=450814997"
        data-type="Link">x</a></td></tr>
        <tr data-type="ModContainer"><td data-type="DisplayName">Tom&#39;s mod</td>
        <td><span class="from-local">Local</span></td></tr>
        <tr data-type="ModContainer"><td data-type="DisplayName">CBA_A3</td>
        <td><a href="http://steamcommunity.com/sharedfiles/filedetails/?id=450814997">x</a></td>
        </tr></table></body></html>"#;
    let preset = preset::parse(html).unwrap();
    assert_eq!(preset.name, "Friday & Sunday");
    let found: Vec<_> = preset
        .mods
        .iter()
        .map(|item| (item.name.as_str(), item.id.as_deref()))
        .collect();
    assert_eq!(found, [("CBA_A3", Some("450814997")), ("Tom's mod", None)]);
    assert!(preset::parse("<html></html>").is_err());
}

#[test]
fn finds_required_mods_that_are_missing() {
    let page = r#"<div class="workshopItemTitle">ace</div>
        <div class="requiredItemsContainer" id="RequiredItems">
        <a href="https://steamcommunity.com/workshop/filedetails/?id=450814997" target="_blank">
        <div class="requiredItem">
            CBA_A3 &amp; more
        </div></a></div>
        <a href="https://steamcommunity.com/id=12345678">someone</a>"#;
    let required = depends::parse(page).unwrap();
    assert_eq!(required, [("450814997".into(), "CBA_A3 & more".into())]);
    assert_eq!(depends::parse("workshopItemTitle"), Some(Vec::new()));
    assert_eq!(
        depends::parse("Sorry"),
        None,
        "an error page proves nothing"
    );

    let home = tempfile::tempdir().unwrap();
    let mut config = workspace(home.path());
    let known = [("1000001".to_owned(), required)].into();
    let gaps = depends::gaps(&config, &config.modsets[0], &known);
    assert_eq!(gaps[0].id, "450814997");
    assert_eq!(gaps[0].needed_by, ["Mod 1000001"]);
    config.modsets[0].outputs[1].mods[0].source = "450814997".into();
    assert!(depends::gaps(&config, &config.modsets[0], &known).is_empty());
}

#[test]
fn lists_own_mods_in_nested_folders() {
    let home = tempfile::tempdir().unwrap();
    let config = workspace(home.path());
    for path in [
        "@Mine/Addons/a.pbo",
        "pack/@Deep/addons/b.pbo",
        "one.pbo",
        ".git/x.pbo",
    ] {
        put(config.paths.sources.join(path), "x");
    }
    let found = server::installed(&config, &server::workshop(&config));
    let names: Vec<_> = found
        .iter()
        .map(|item| (item.source.as_str(), item.own, item.file))
        .collect();
    for expected in [
        ("1000001", false, false),
        ("@Mine", true, false),
        ("pack/@Deep", true, false),
        ("one.pbo", true, true),
    ] {
        assert!(names.contains(&expected), "{expected:?} in {names:?}");
    }
    assert_eq!(names.len(), 5, "{names:?}");
}

#[cfg(unix)]
mod unix {
    use std::{
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        thread::sleep,
        time::{Duration, Instant},
    };

    use stepon::arma_server::{ServerManager, ServerStatus, battleye_config, write_battleye};

    use super::*;

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn script(home: &Path, body: &str) -> PathBuf {
        let path = home.join("server/arma3server.sh");
        put(&path, &format!("#!/bin/sh\n{body}\n"));
        chmod(&path, 0o755);
        path
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_failed_swap_changes_no_folder_and_keeps_the_backup() {
        let home = tempfile::tempdir().unwrap();
        let mut config = workspace(home.path());
        config.modsets[0].outputs[1].server_only = true;
        let mut state = State::default();
        let source = config.paths.workshop.join("1000001/addons/1000001.pbo");
        build(&config, &mut state).unwrap();
        put(&source, "second");
        build(&config, &mut state).unwrap();
        let backup = config
            .paths
            .output
            .join(".previous/Set/@One/Addons/1000001.pbo");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "1000001");

        // The second root refuses, after the first could already have changed.
        put(&source, "third one");
        put(
            config.paths.workshop.join("1000002/addons/1000002.pbo"),
            "new",
        );
        let locked = config.paths.server_mods.join("@Two");
        chmod(&locked, 0o555);
        let failed = build(&config, &mut state);
        chmod(&locked, 0o755);
        if failed.is_ok() {
            return; // Permissions don't bind the root user.
        }
        let live = |root: &Path, file: &str| fs::read_to_string(root.join(file)).unwrap();
        assert_eq!(
            live(&config.paths.output, "@One/Addons/1000001.pbo"),
            "second"
        );
        assert_eq!(
            live(&config.paths.server_mods, "@Two/Addons/1000002.pbo"),
            "1000002"
        );
        assert_eq!(fs::read_to_string(&backup).unwrap(), "1000001");
        engine::restore(&config, &config.modsets[0]).unwrap();
        assert_eq!(
            live(&config.paths.output, "@One/Addons/1000001.pbo"),
            "1000001"
        );
    }

    #[test]
    fn secrets_are_readable_by_their_owner_only() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("app");
        config::save(&folder, &workspace(home.path())).unwrap();
        let file = folder.join("config.toml");
        let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o600);
        // Files from older versions are tightened when read.
        chmod(&file, 0o644);
        config::load(&folder).unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn battleye_gets_the_rcon_settings_and_keeps_the_rest() {
        let home = tempfile::tempdir().unwrap();
        let mut config = workspace(home.path());
        config.paths.server_exe = script(home.path(), "exit 0");
        let mut profile = ServerProfile {
            name: "A".into(),
            port: 2402,
            ..Default::default()
        };
        let file = battleye_config(&config, &profile).unwrap();
        write_battleye(&config, &profile).unwrap();
        assert!(!file.exists(), "nothing without a password");
        put(&file, "RConPassword old\nRestrictRCon 1\nrconport 1\n");
        profile.rcon_password = "secret".into();
        write_battleye(&config, &profile).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "RConPassword secret\nRConPort 2406\nRestrictRCon 1\n"
        );
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        profile.extra_args = format!("-bepath={}", home.path().join("be").display());
        write_battleye(&config, &profile).unwrap();
        assert!(home.path().join("be/beserver_x64.cfg").is_file());
    }

    /// Logs its arguments to an .rpt in its profiles folder, like the real server.
    const LOGS: &str = r#"for a in "$@"; do case "$a" in -profiles=*) p="${a#-profiles=}";; esac; done
mkdir -p "$p"
echo "args $*" > "$p/run_$$.rpt"
exec sleep 30"#;

    #[test]
    fn servers_are_found_again_and_keep_their_own_log() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("app");
        fs::create_dir_all(&folder).unwrap();
        let mut config = workspace(home.path());
        config.paths.server_exe = script(home.path(), LOGS);
        build(&config, &mut State::default()).unwrap();
        let logs = home.path().join("logs");
        put(logs.join("old.rpt"), "an earlier run\n");
        sleep(Duration::from_millis(2100));
        config.servers = vec![ServerProfile {
            name: "A".into(),
            profiles_dir: logs.clone(),
            extra_mods: vec!["@One".into()],
            headless_clients: 1,
            ..Default::default()
        }];
        let mut manager = ServerManager::open(&folder);
        manager.start(&config, &config.servers[0]).unwrap();
        until("no log", || {
            manager.poll(&config, Some("A"));
            manager
                .rpt_tailer("A")
                .is_some_and(|tail| !tail.lines.is_empty())
        });
        let line = manager.rpt_tailer("A").unwrap().lines[0].clone();
        assert!(
            line.starts_with("args") && !line.contains("-client"),
            "{line}"
        );
        until("no client log", || {
            fs::read_dir(logs.join("HC1")).is_ok_and(|mut files| files.next().is_some())
        });
        drop(manager);

        // Another window, or a scheduled build, knows that the server still runs.
        let mut manager = ServerManager::open(&folder);
        assert!(matches!(manager.status("A"), ServerStatus::Running { .. }));
        assert_eq!(manager.hc_counts("A"), (1, 1));
        let error = release::check_servers(&manager, &config, &[&config.modsets[0]], &[]);
        assert!(error.unwrap_err().contains('A'));
        // It keeps blocking what it loaded, even after its profile changed.
        config.servers[0].extra_mods.clear();
        assert!(release::check_servers(&manager, &config, &[&config.modsets[0]], &[]).is_err());

        manager.begin_stop(&config.servers[0], false);
        assert_eq!(manager.status("A"), ServerStatus::Stopping);
        until("still stopping", || {
            manager.poll(&config, None);
            manager.status("A") == ServerStatus::Stopped
        });
        assert_eq!(ServerManager::open(&folder).running_count(), 0);
    }

    #[test]
    fn a_crash_is_reported_once_and_restarted_later() {
        let home = tempfile::tempdir().unwrap();
        let mut config = workspace(home.path());
        config.paths.server_exe = script(home.path(), "exit 3");
        config.servers = vec![ServerProfile {
            name: "A".into(),
            auto_restart: true,
            ..Default::default()
        }];
        let mut manager = ServerManager::default();
        manager.start(&config, &config.servers[0]).unwrap();
        let mut crashes = Vec::new();
        until("fewer than two crashes", || {
            let events = manager.poll_events(&config, None);
            crashes.extend(events.into_iter().filter(|event| event.crash.is_some()));
            crashes.len() == 2
        });
        assert!(crashes[0].alert && !crashes[1].alert);
        assert_eq!(crashes[0].crash, Some(("A".into(), Some(3), true)));
        assert!(crashes[1].notice.as_ref().unwrap_err().contains("10s"));
        // Stopping by hand ends the series.
        manager.stop("A").unwrap();
        assert_eq!(manager.status("A"), ServerStatus::Stopped);
    }
}

#[test]
fn processes_are_told_apart_from_ones_that_reuse_their_id() {
    use stepon::proc::Identity;
    let own = Identity::of(std::process::id()).unwrap();
    assert!(own.alive());
    let other = Identity {
        started: own.started + 1,
        ..own
    };
    assert!(!other.alive());
}

#[test]
fn a_removed_repository_is_kept_and_never_replaces_an_older_one() {
    let home = tempfile::tempdir().unwrap();
    let mut config = blank();
    config.paths.repos = home.path().join("repos");
    config.paths.output = home.path().join("output");
    let removed = config.paths.repos.join(".removed");
    for text in ["first", "second"] {
        put(config.paths.repos.join("Main/@Own/a.pbo"), text);
        repo::put_away(&config, "Main").unwrap();
        assert!(server::repositories(&config).unwrap().is_empty());
    }
    let read = |name: &str| fs::read_to_string(removed.join(name).join("@Own/a.pbo")).unwrap();
    assert_eq!(
        (read("Main"), read("Main (2)")),
        ("first".into(), "second".into())
    );
    for name in ["Main", "..", ".removed", ""] {
        assert!(repo::put_away(&config, name).is_err(), "{name}");
    }
}
