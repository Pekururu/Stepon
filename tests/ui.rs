//! Drives the real app against a simulated server. `STEPON_SHOTS` names a folder for screenshots.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::{Key, Modifiers, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use stepon::{
    config::{self, Config, Copy, Link, Mod, Modset, Output},
    ui::App,
    updates,
};

fn put(path: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Eight modsets of made-up mods, enough to fill the lists.
fn modsets() -> Vec<Modset> {
    let output = |folder: &str, copy: Copy, start: usize, names: &[String]| Output {
        folder: folder.into(),
        server_only: false,
        mods: names
            .iter()
            .enumerate()
            .map(|(index, name)| Mod {
                name: name.clone(),
                source: match copy {
                    Copy::File => format!("Settings\\{name}"),
                    _ => (start + index).to_string(),
                },
                copy,
                into: match copy {
                    Copy::Mod => format!("@{name}"),
                    _ => String::new(),
                },
                sign: matches!(copy, Copy::File | Copy::Pbos),
                group: String::new(),
                enabled: true,
                exclude: Vec::new(),
            })
            .collect(),
    };
    let named = |prefix: &str, count: usize| -> Vec<String> {
        (1..=count).map(|n| format!("{prefix}_{n:02}")).collect()
    };
    let files = ["settings.pbo", "Template_Base.pbo", "Template_Gear.pbo"].map(String::from);
    let mut merged = output("@Main_Mods", Copy::Pbos, 3000000001, &named("Feature", 29));
    merged.mods[0].name = "Fire_Effects".into();
    for item in &mut merged.mods[2..4] {
        item.group = "Christmas".into();
    }
    merged.mods[4].group = "April".into();
    merged.mods[4].enabled = false;
    let mut found = vec![Modset {
        name: "Main_Mods".into(),
        outputs: vec![
            output("@Main_Core", Copy::File, 0, &files),
            merged,
            output("Main_Optional", Copy::Mod, 3000000101, &named("Option", 8)),
            output(
                "@Main_Terrain",
                Copy::Addons,
                3000000201,
                &named("Terrain", 5),
            ),
        ],
    }];
    for (index, (name, count)) in [
        ("Modern_Mods", 36),
        ("Coop_Mods", 7),
        ("Classic_Mods", 1),
        ("Training_Mods", 34),
        ("Editor_Mods", 5),
        ("Test_Server", 7),
        ("Small_Pack", 4),
    ]
    .into_iter()
    .enumerate()
    {
        let mut names = named(name.split('_').next().unwrap(), count);
        if index == 0 {
            names[9] = "Missing_Map".into();
        }
        let start = 3000001001 + index * 1000;
        found.push(Modset {
            name: name.into(),
            outputs: vec![output(&format!("@{name}"), Copy::Addons, start, &names)],
        });
    }
    found
}

/// The made-up modsets with tiny stand-in mods. Missing_Map has no files.
fn server(home: &Path) -> Config {
    let mut config = Config {
        modsets: modsets(),
        ..Default::default()
    };
    config.links = config
        .modsets
        .iter()
        .flat_map(|modset| &modset.outputs)
        .map(|output| Link {
            name: output.folder.clone(),
            target: output.folder.clone(),
        })
        .collect();
    config.options.ignored_repos = vec!["Scripts".into()];
    let paths = &mut config.paths;
    paths.workshop = home.join("workshop");
    paths.sources = home.join("Source");
    paths.repos = home.join("Repositories");
    paths.output = home.join("Repos/Mods");
    paths.server_mods = home.join("ServerMods");
    paths.server_keys = home.join("server/keys");
    paths.game_keys = home.join("game/keys");
    #[cfg(windows)]
    {
        paths.signer = home.join("sign.cmd");
        put(&paths.signer, "@echo signed> \"%~2.Example.bisign\"\r\n");
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        paths.signer = home.join("sign.sh");
        put(
            &paths.signer,
            "#!/bin/sh\nprintf 'signed' > \"$2.Example.bisign\"\n",
        );
        fs::set_permissions(&paths.signer, fs::Permissions::from_mode(0o755)).unwrap();
    }
    paths.private_key = home.join("keys/Example.biprivatekey");
    put(&paths.private_key, "secret");
    put(paths.private_key.with_extension("bikey"), "key");
    put(paths.game_keys.join("a3.bikey"), "a3");
    put(paths.server_keys.join("a3.bikey"), "a3");
    put(paths.server_keys.join("stranger.bikey"), "s");
    for repository in ["Main", "Modern", "Coop", "Training", "Scripts"] {
        fs::create_dir_all(paths.repos.join(repository)).unwrap();
    }
    put(
        paths.workshop.join("1111111111/meta.cpp"),
        "name = \"Forgotten Mod\";",
    );
    for item in config
        .modsets
        .iter()
        .flat_map(|modset| &modset.outputs)
        .flat_map(|output| &output.mods)
    {
        if item.name == "Missing_Map" {
            continue;
        }
        let root = config.source(&item.source);
        if item.copy == Copy::File {
            put(root, "pbo");
        } else {
            let name = item
                .source
                .rsplit(['\\', '/'])
                .next()
                .unwrap()
                .replace('@', "");
            put(root.join(format!("addons/{name}.pbo")), "pbo");
            put(root.join(format!("addons/{name}.pbo.author.bisign")), "sig");
            put(root.join(format!("keys/{name}.bikey")), &name);
        }
    }
    config
}

fn start(folder: &Path) -> Harness<'static, App> {
    let folder = folder.to_owned();
    // egui_kittest 0.32 clicks at physical coordinates: keep the scale at 1.
    let mut harness = Harness::builder()
        .with_size(vec2(1280.0, 860.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(0.05)
        .build_eframe(|cc| App::new(&cc.egui_ctx, folder));
    settle(&mut harness);
    harness
}

fn settle(harness: &mut Harness<App>) {
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(25));
        harness.step();
    }
}

fn click(harness: &mut Harness<App>, label: &str) {
    // Buttons that change files are off while a scan runs.
    let start = Instant::now();
    while harness.get_by_label(label).accesskit_node().is_disabled() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{label} stays off"
        );
        settle(harness);
    }
    harness.get_by_label(label).click();
    settle(harness);
}

fn wait(what: &str, harness: &mut Harness<App>, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(50),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(25));
        harness.step();
    }
    settle(harness);
}

fn shot(harness: &mut Harness<App>, name: &str) {
    // Check the entire painted input background, including its vertical padding.
    // Text alone can still fit when the next row overlaps the control.
    if matches!(name, "installation" | "repository-workspace" | "basics") {
        let mut controls = Vec::new();
        for shape in &harness.output().shapes {
            if let Shape::Rect(panel) = &shape.shape
                && panel.fill.is_opaque()
                && panel.rect.width() >= 80.0
                && (32.0..=34.0).contains(&panel.rect.height())
            {
                let current = panel.rect;
                for previous in &controls {
                    assert!(
                        !current.expand(7.0).intersects(*previous),
                        "{name}: controls too close {previous:?} and {current:?}"
                    );
                }
                controls.push(current);
            }
        }
        assert!(controls.len() >= 3, "{name}: expected setup controls");
    }
    // Inspect painted bounds even in CI without screenshot rendering. The modal
    // backdrop starts a separate layer whose text may cover the underlying page.
    use eframe::egui::Shape;
    let mut lines: Vec<(eframe::egui::Rect, &str)> = Vec::new();
    // An open menu is meant to cover the page.
    let menu = name.starts_with("menu-");
    for shape in harness.output().shapes.iter().filter(|_| !menu) {
        match &shape.shape {
            Shape::Rect(panel)
                if panel.fill.a() > 0 && panel.rect.contains_rect(harness.ctx.screen_rect()) =>
            {
                lines.clear()
            }
            Shape::Rect(panel) if panel.fill.is_opaque() => {
                let painted = panel.rect.intersect(shape.clip_rect);
                for (bounds, value) in &lines {
                    assert!(
                        !painted.intersects(bounds.shrink(1.0)),
                        "{name}: control covers {value:?}"
                    );
                }
            }
            Shape::Text(text) => {
                let bounds = text
                    .galley
                    .rect
                    .translate(text.pos.to_vec2())
                    .intersect(shape.clip_rect);
                if bounds.is_positive() {
                    let value = text.galley.text();
                    for (prev, other) in &lines {
                        assert!(
                            !bounds.shrink(1.0).intersects(*prev),
                            "{name}: {other:?} overlaps {value:?}"
                        );
                    }
                    lines.push((bounds, value));
                }
            }
            _ => {}
        }
    }
    if let Some(folder) = std::env::var_os("STEPON_SHOTS") {
        let image = harness.render().expect("render");
        image
            .save(Path::new(&folder).join(format!("{name}.png")))
            .unwrap();
    }
}

#[test]
fn builds_and_tracks_changes() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let config = server(home.path());
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    click(&mut app, "Mods");
    shot(&mut app, "modsets-new");
    click(&mut app, "More");
    shot(&mut app, "menu-mods");
    click(&mut app, "Preview build");
    shot(&mut app, "preview");
    click(&mut app, "Close");

    click(&mut app, "Build Main_Mods");
    shot(&mut app, "builds-running");
    let state = || config::load_state(&folder).unwrap();
    wait("Main_Mods build", &mut app, || state().history.len() == 1);
    assert_eq!(
        state().history[0].result,
        config::Outcome::Built,
        "{}",
        state().history[0].detail
    );
    let mods = config.paths.output.join("@Main_Mods/Addons");
    assert!(mods.join("3000000001.pbo.Example.bisign").exists());
    assert!(
        config
            .paths
            .output
            .join("Main_Optional/@Option_01/addons/3000000101.pbo")
            .exists()
    );
    assert!(!mods.join("3000000005.pbo").exists(), "April mods are off");
    shot(&mut app, "builds-done");

    put(
        config.source("3000000002").join("addons/3000000002.pbo"),
        "newer pbo",
    );
    click(&mut app, "Modsets");
    click(&mut app, "More");
    click(&mut app, "Rescan");
    shot(&mut app, "modsets");
    click(&mut app, "More");
    click(&mut app, "Build all changed");
    wait("rebuild", &mut app, || state().history.len() == 2);
    assert_eq!(state().history[0].modset, "Main_Mods");
    click(&mut app, "Modsets");
    click(&mut app, "More");
    click(&mut app, "Restore previous build");
    click(&mut app, "Restore Build");
    wait("restore", &mut app, || state().history.len() == 3);
    assert_eq!(
        fs::read_to_string(mods.join("3000000002.pbo")).unwrap(),
        "pbo"
    );
    click(&mut app, "Modsets");

    // Switch a seasonal group off
    click(&mut app, "Christmas");
    let saved = config::load(&folder).unwrap();
    let christmas = saved.modsets[0]
        .outputs
        .iter()
        .flat_map(|output| &output.mods)
        .filter(|item| item.group == "Christmas");
    assert!(christmas.clone().count() == 2 && christmas.clone().all(|item| !item.enabled));
    click(&mut app, "Christmas");

    // Modern_Mods misses a map, so nothing may start
    click(&mut app, "Modern_Mods");
    click(&mut app, "Build Modern_Mods");
    shot(&mut app, "missing");
    assert_eq!(state().history.len(), 3);
    click(&mut app, "Build Without Them");
    wait("Modern_Mods build", &mut app, || state().history.len() == 4);
    assert!(state().history[0].detail.contains("Missing_Map"));
}

#[test]
fn edits_the_config() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    config::save(&folder, &server(home.path())).unwrap();
    let mut app = start(&folder);
    click(&mut app, "Mods");
    click(&mut app, "Edit settings.pbo");
    shot(&mut app, "edit-mod");
    click(&mut app, "Cancel");
    click(&mut app, "Edit settings.pbo");
    click(&mut app, "Remove Mod");
    shot(&mut app, "confirm");
    click(&mut app, "Remove Mod");
    assert_eq!(
        config::load(&folder).unwrap().modsets[0].outputs[0]
            .mods
            .len(),
        2
    );

    click(&mut app, "New");
    click(&mut app, "Empty modset");
    app.get_by_label("Modset name").focus();
    settle(&mut app);
    app.get_by_label("Modset name").type_text("New_Mods");
    settle(&mut app);
    click(&mut app, "Create Modset");
    assert_eq!(
        config::load(&folder).unwrap().modsets.last().unwrap().name,
        "New_Mods"
    );

    click(&mut app, "Add mods");
    click(&mut app, "Add by link or folder");
    for (field, text) in [
        ("Name", "Test Mod"),
        (
            "Source",
            "https://steamcommunity.com/sharedfiles/filedetails/?id=3000000001&searchtext=",
        ),
    ] {
        app.get_by_label(field).focus();
        settle(&mut app);
        app.get_by_label(field).type_text(text);
        settle(&mut app);
    }
    click(&mut app, "Save Mod");
    let saved = config::load(&folder).unwrap();
    assert_eq!(
        saved.modsets.last().unwrap().outputs[0].mods[0].source,
        "3000000001"
    );
}

#[test]
fn every_screen_works() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let config = server(home.path());
    config::save(&folder, &config).unwrap();
    for name in ["@Main_Mods", "@Coop_Mods"] {
        fs::create_dir_all(config.paths.output.join(name)).unwrap();
    }
    let mut app = start(&folder);
    shot(&mut app, "overview");
    for (tab, name) in [
        ("Mods", "mods"),
        ("Workshop", "workshop"),
        ("Repositories", "repository"),
        ("Servers", "servers"),
        ("Settings", "settings"),
        ("Mods", "mods-return"),
        ("Builds", "builds-empty"),
    ] {
        click(&mut app, tab);
        shot(&mut app, name);
    }
    click(&mut app, "Mods");
    app.get_all_by_label("Folder options")
        .next()
        .unwrap()
        .click();
    settle(&mut app);
    shot(&mut app, "menu-folder");
    click(&mut app, "Make server-only");
    assert!(config::load(&folder).unwrap().modsets[0].outputs[0].server_only);
    click(&mut app, "Undo");
    assert!(!config::load(&folder).unwrap().modsets[0].outputs[0].server_only);
    click(&mut app, "Repositories");
    click(&mut app, "More");
    shot(&mut app, "menu-more");
    click(&mut app, "All links");
    shot(&mut app, "links");
    click(&mut app, "Back to repositories");
    click(&mut app, "Share");
    shot(&mut app, "menu-share");
    app.key_press(Key::Escape);
    settle(&mut app);
    // Generate Ed25519 repo signing key in Settings, then configure groups/events, publish and check.
    click(&mut app, "Settings");
    click(&mut app, "Signing");
    shot(&mut app, "signing");
    click(&mut app, "Generate Ed25519 Key");
    assert!(folder.join("stepoff-repo.key").is_file());
    put(
        config.paths.repos.join("Coop/@Coop_Mods/Addons/a.pbo"),
        "pbo",
    );
    click(&mut app, "Repositories");
    click(&mut app, "More");
    click(&mut app, "Rescan");
    click(&mut app, "Events");
    click(&mut app, "Groups");
    click(&mut app, "New Group");
    shot(&mut app, "groups");
    click(&mut app, "Back to events");
    click(&mut app, "New Event");
    shot(&mut app, "events");
    click(&mut app, "More");
    click(&mut app, "Publish only");
    wait("repo publish", &mut app, || {
        config
            .paths
            .repos
            .join("Coop/.stepoff-repo/repo.sig")
            .is_file()
    });
    assert!(
        config
            .paths
            .repos
            .join("Coop/.stepoff-repo/autoconfig.json")
            .is_file()
    );
    click(&mut app, "More");
    click(&mut app, "Check files again");
    click(&mut app, "History");
    shot(&mut app, "changes");

    // Create a server profile and inspect Mods + Live RPT tabs.
    click(&mut app, "Servers");
    click(&mut app, "New");
    for label in ["Continue", "Continue", "Review", "Save profile"] {
        click(&mut app, label);
    }
    shot(&mut app, "status");
    click(&mut app, "Configuration");
    shot(&mut app, "gameplay");
    click(&mut app, "Missions");
    shot(&mut app, "missions");
    click(&mut app, "Advanced");
    shot(&mut app, "profile");
    click(&mut app, "Loadout");
    shot(&mut app, "servermods");
    click(&mut app, "Console");
    shot(&mut app, "rpt");
    click(&mut app, "Advanced");

    click(&mut app, "More");
    shot(&mut app, "menu-server");
    click(&mut app, "Server keys");
    shot(&mut app, "keys");
    click(&mut app, "Install Keys");
    let installed = config.paths.server_keys.join("Example.bikey");
    wait("keys", &mut app, || installed.exists());
    assert!(config.paths.server_keys.join("stranger.bikey").exists());
    click(&mut app, "More");
    click(&mut app, "Remove unused keys");
    click(&mut app, "Remove Keys");
    let stranger = config.paths.server_keys.join("stranger.bikey");
    wait("unused keys", &mut app, || !stranger.exists());
    assert!(folder.join("replaced-keys").exists());
}

#[test]
fn every_screen_fits_the_smallest_window() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    config.servers.push(config::ServerProfile {
        name: "Local".into(),
        ..Default::default()
    });
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Mods");
    shot(&mut app, "small");
    click(&mut app, "Edit settings.pbo");
    shot(&mut app, "edit-mod-small");
    click(&mut app, "Cancel");
    for tab in [
        "Workshop",
        "Repositories",
        "Player settings",
        "Events",
        "Groups",
        "Contents",
        "Servers",
        "Loadout",
        "Advanced",
        "Status",
        "Settings",
        "Signing",
        "Building",
        "Server & SteamCMD",
        "Notifications",
        "Mods",
        "Builds",
    ] {
        click(&mut app, tab);
        shot(&mut app, &format!("small-{tab}"));
        let dialog = match tab {
            "Contents" => Some("Add single folder"),
            "Repositories" => Some("New"),
            "Events" => Some("Release"),
            _ => None,
        };
        if let Some(button) = dialog {
            click(&mut app, button);
            shot(&mut app, &format!("dialog-{tab}"));
            click(&mut app, "Cancel");
        }
        if tab == "Player settings" {
            for part in ["Who can download", "Game servers in Stepoff", "Advanced"] {
                click(&mut app, part);
            }
            click(&mut app, "Username and password");
            shot(&mut app, "open-Player settings");
        }
        if matches!(tab, "Advanced" | "Player settings") {
            let field = match tab {
                "Advanced" => "Auto-restart on crash",
                _ => "TeamSpeak URL",
            };
            app.get_by_label(field).scroll_to_me();
            settle(&mut app);
            shot(&mut app, &format!("bottom-{tab}"));
        }
    }
    click(&mut app, "Workshop");
    app.key_press_modifiers(Modifiers::COMMAND, Key::F);
    settle(&mut app);
    shot(&mut app, "search");
    app.get_by_label("Search").type_text("Fire_Eff");
    settle(&mut app);
    shot(&mut app, "search-found");
    app.key_press(Key::Enter);
    settle(&mut app);
    shot(&mut app, "search-filter");
    assert!(app.query_by_label("Open search").is_some());
    click(&mut app, "Show all");
    // Straight to a server from anywhere.
    click(&mut app, "Open search");
    app.get_by_label("Search").type_text("Local");
    settle(&mut app);
    click(&mut app, "Go to Local");
    app.get_by_label("Start Server");
}

#[test]
fn a_damaged_config_blocks_saving() {
    let home = tempfile::tempdir().unwrap();
    put(home.path().join("config.toml"), "broken [");
    let mut app = start(home.path());
    click(&mut app, "Mods");
    click(&mut app, "New");
    click(&mut app, "Empty modset");
    app.get_by_label("Modset name").focus();
    settle(&mut app);
    app.get_by_label("Modset name").type_text("X");
    settle(&mut app);
    click(&mut app, "Create Modset");
    assert_eq!(
        fs::read_to_string(home.path().join("config.toml")).unwrap(),
        "broken ["
    );
}

#[test]
fn narrow_window_keeps_long_lists_reachable() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    config.modsets[0].name = "Long_modset_name_for_narrow_window_testing".into();
    let repo = config.repo_config_mut("Coop");
    for i in 1..=16 {
        repo.addon_groups.push(config::AddonGroup {
            name: format!("Long group name {i}"),
            ..Default::default()
        });
        repo.events.push(config::RepoEvent {
            name: format!("Long event name {i}"),
            ..Default::default()
        });
        repo.servers.push(config::ServerEntry {
            name: format!("Favorite {i}"),
            host: "localhost".into(),
            ..Default::default()
        });
    }
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Mods");
    shot(&mut app, "long-modset");
    click(&mut app, "Repositories");
    click(&mut app, "Player settings");
    click(&mut app, "Game servers in Stepoff");
    app.get_by_label("TeamSpeak URL").scroll_to_me();
    settle(&mut app);
    shot(&mut app, "many-favorites");
    for (tab, last, field) in [
        ("Events", "Long event name 16", "Event name"),
        ("Groups", "Long group name 16", "Group name"),
    ] {
        click(&mut app, tab);
        app.get_by_label(last).scroll_to_me();
        settle(&mut app);
        click(&mut app, last);
        assert_eq!(app.get_by_label(field).value().as_deref(), Some(last));
        shot(&mut app, &format!("many-{tab}"));
    }
}

#[test]
fn first_run_is_optional_and_creates_a_clean_profile() {
    let home = tempfile::tempdir().unwrap();
    let mut app = start(home.path());
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    shot(&mut app, "welcome");
    click(&mut app, "Create a new server");
    shot(&mut app, "installation");
    click(&mut app, "Continue");
    shot(&mut app, "basics");
    click(&mut app, "Continue");
    shot(&mut app, "choose-mods");
    click(&mut app, "Review");
    shot(&mut app, "review");
    assert!(!home.path().join("config.toml").exists());
    click(&mut app, "Save profile");
    let config = config::load(home.path()).unwrap();
    assert!(config.modsets.is_empty() && config.links.is_empty());
    assert_eq!(config.servers.len(), 1);
    assert!(config.servers[0].config_file.is_file());
    click(&mut app, "Overview");
    shot(&mut app, "first-server");
    drop(app);
    let mut reopened = start(home.path());
    click(&mut reopened, "Arma 3 Server");
    shot(&mut reopened, "reopened");
}

#[test]
#[cfg(unix)]
fn fresh_setup_starts_and_stops_a_local_process() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let exe = stepon::setup::clean(&home.path().join("workspace"))
        .paths
        .server_exe;
    put(
        &exe,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > start-log\nexec sleep 45\n",
    );
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let port = (26000u16..31000)
        .step_by(10)
        .find(|p| (*p..*p + 6).all(|n| std::net::UdpSocket::bind(("0.0.0.0", n)).is_ok()))
        .unwrap();
    let mut app = start(home.path());
    click(&mut app, "Create a new server");
    click(&mut app, "Continue");
    app.get_by_label("Game port").focus();
    settle(&mut app);
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    settle(&mut app);
    app.get_by_label("Game port").type_text(&port.to_string());
    settle(&mut app);
    click(&mut app, "Continue");
    click(&mut app, "Review");
    click(&mut app, "Save and start");
    let log = exe.with_file_name("start-log");
    wait("local process", &mut app, || log.exists());
    shot(&mut app, "process-running");
    click(&mut app, "Stop");
    let cfg = config::load(home.path()).unwrap();
    let args = fs::read_to_string(log).unwrap();
    assert!(args.contains(&format!("-port={port}")));
    assert!(args.contains(&format!("-config={}", cfg.servers[0].config_file.display())));

    // Start keeps what was typed under Configuration.
    let start = Instant::now();
    while app.query_by_label("Start Server").is_none() {
        assert!(start.elapsed() < Duration::from_secs(30), "does not stop");
        settle(&mut app);
    }
    let log = exe.with_file_name("start-log");
    fs::remove_file(&log).unwrap();
    click(&mut app, "Configuration");
    fill(&mut app, "Server name", " Night Ops");
    shot(&mut app, "unsaved");
    click(&mut app, "Start Server");
    wait("second start", &mut app, || log.exists());
    let now = config::load(home.path()).unwrap().servers[0]
        .config_file
        .clone();
    assert_ne!(now, cfg.servers[0].config_file);
    assert!(fs::read_to_string(now).unwrap().contains("Night Ops"));
    click(&mut app, "Stop");
}

#[test]
fn repository_only_setup_and_workshop_to_modset() {
    let home = tempfile::tempdir().unwrap();
    let mut app = start(home.path());
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Set up a repository");
    click(&mut app, "Check storage");
    shot(&mut app, "repository-workspace");
    click(&mut app, "Create workspace");
    shot(&mut app, "create-repository");
    app.get_by_label("Repository name").focus();
    settle(&mut app);
    app.get_by_label("Repository name").type_text("Main");
    settle(&mut app);
    click(&mut app, "Create Repo");
    let cfg = config::load(home.path()).unwrap();
    assert!(cfg.servers.is_empty() && cfg.paths.repos.join("Main").is_dir());
    // Overview leads to the next step.
    click(&mut app, "Overview");
    shot(&mut app, "overview-empty");
    click(&mut app, "Make a modset");
    app.get_by_label("Modset name");
    click(&mut app, "Cancel");
    click(&mut app, "Mods");
    click(&mut app, "New");
    click(&mut app, "Empty modset");
    app.get_by_label("Modset name").focus();
    settle(&mut app);
    app.get_by_label("Modset name").type_text("Coop");
    settle(&mut app);
    click(&mut app, "Create Modset");
    click(&mut app, "Workshop");
    app.get_by_label("Workshop URL or ID").focus();
    settle(&mut app);
    app.get_by_label("Workshop URL or ID")
        .type_text("https://steamcommunity.com/sharedfiles/filedetails/?id=12345678");
    settle(&mut app);
    click(&mut app, "Add to modset");
    click(&mut app, "Select");
    shot(&mut app, "workshop-add");
    click(&mut app, "Save Mod");
    let cfg = config::load(home.path()).unwrap();
    let item = &cfg.modsets[0].outputs[0].mods[0];
    assert_eq!(item.source, "12345678");
    assert!(!item.sign);
    click(&mut app, "Select @12345678 for update");
    shot(&mut app, "workshop-selected");
    click(&mut app, "Clear selection (1)");
    click(&mut app, "Overview");
    click(&mut app, "Get missing mods");
    app.get_by_label("Select @12345678 for update");
}

#[test]
fn existing_server_configuration_stays_external() {
    let home = tempfile::tempdir().unwrap();
    let exe = stepon::setup::clean(&home.path().join("workspace"))
        .paths
        .server_exe;
    let cfg = exe.with_file_name("original.cfg");
    put(&exe, "fixture");
    put(&cfg, "custom = 1;");
    let mut app = start(home.path());
    click(&mut app, "Manage an existing server");
    app.get_by_label("Existing server.cfg").focus();
    settle(&mut app);
    app.get_by_label("Existing server.cfg")
        .type_text(cfg.to_str().unwrap());
    settle(&mut app);
    for button in [
        "Continue",
        "Continue",
        "Review",
        "Save profile",
        "Configuration",
    ] {
        click(&mut app, button);
    }
    shot(&mut app, "external-config");
    assert_eq!(
        config::load(home.path()).unwrap().servers[0].config_file,
        cfg
    );
    assert_eq!(fs::read_to_string(cfg).unwrap(), "custom = 1;");
    assert!(!home.path().join("servers").exists());
}

#[test]
fn skipping_the_setup_starts_empty() {
    let home = tempfile::tempdir().unwrap();
    let mut app = start(home.path());
    click(&mut app, "Skip setup");
    let c = config::load(home.path()).unwrap();
    assert!(home.path().join("config.toml").is_file());
    assert!(c.modsets.is_empty() && c.links.is_empty() && c.servers.is_empty());
}

fn fill(app: &mut Harness<App>, field: &str, text: &str) {
    app.get_by_label(field).focus();
    settle(app);
    app.get_by_label(field).type_text(text);
    settle(app);
}

/// Moves the pointer, and presses or releases it.
fn point(app: &mut Harness<App>, pos: eframe::egui::Pos2, press: Option<bool>) {
    use eframe::egui::{Event, PointerButton};
    let events = &mut app.input_mut().events;
    events.push(Event::PointerMoved(pos));
    if let Some(pressed) = press {
        events.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

#[test]
fn many_mods_are_added_reordered_and_undone_at_once() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    config.modsets.truncate(1);
    put(
        config.paths.sources.join("@Forgotten Own/addons/own.pbo"),
        "own",
    );
    put(config.source("1111111111").join("addons/f.pbo"), "f");
    config::save(&folder, &config).unwrap();
    let load = || config::load(&folder).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Mods");
    let before = load().modsets[0].outputs.len();

    click(&mut app, "Add mods");
    fill(&mut app, "Find installed mods", "Forgotten");
    click(&mut app, "Choose Forgotten Mod");
    click(&mut app, "Choose @Forgotten Own");
    shot(&mut app, "browse");
    click(&mut app, "Keep as own mods");
    shot(&mut app, "browse-own");
    click(&mut app, "Add 2 Mods");
    let outputs = load().modsets[0].outputs.clone();
    assert_eq!(outputs.len(), before + 2);
    assert!(
        outputs
            .iter()
            .any(|output| output.folder == "@Forgotten Mod")
    );
    click(&mut app, "Undo");
    assert_eq!(load().modsets[0].outputs.len(), before);

    // Copies get folders of their own.
    click(&mut app, "More");
    click(&mut app, "Duplicate modset");
    assert_eq!(load().modsets.len(), 2);
    assert_ne!(
        load().modsets[1].outputs[0].folder,
        load().modsets[0].outputs[0].folder
    );
    app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    settle(&mut app);
    assert_eq!(load().modsets.len(), 1);

    // Drag the first mod onto the third.
    let names = || -> Vec<String> {
        let mods = &load().modsets[0].outputs[0].mods;
        mods.iter().map(|item| item.name.clone()).collect()
    };
    let old = names();
    let at =
        |app: &Harness<App>, name: &str| app.get_by_label(&format!("Edit {name}")).rect().center();
    let (from, to) = (at(&app, &old[0]), at(&app, &old[2]));
    point(&mut app, from, Some(true));
    settle(&mut app);
    point(&mut app, to, None);
    settle(&mut app);
    shot(&mut app, "reorder");
    point(&mut app, to, Some(false));
    settle(&mut app);
    let new = names();
    assert_eq!(new[..3], [old[1].clone(), old[2].clone(), old[0].clone()]);
}

#[test]
fn a_mod_can_stay_separate() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    config.modsets.truncate(1);
    put(config.source("1111111111").join("addons/f.pbo"), "f");
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Mods");
    click(&mut app, "Add mods");
    click(&mut app, "Add by link or folder");
    fill(&mut app, "Source", "1111111111");
    // Leaving the field fills in the name that Steam gave the mod.
    app.get_by_label("Output folder").focus();
    settle(&mut app);
    assert_eq!(
        app.get_by_label("Name").value().as_deref(),
        Some("Forgotten Mod")
    );
    click(&mut app, "Keep as its own mod");
    shot(&mut app, "add-own");
    click(&mut app, "Advanced options");
    shot(&mut app, "add-advanced");
    click(&mut app, "Save Mod");
    let saved = config::load(&folder).unwrap();
    let output = saved.modsets[0].outputs.last().unwrap();
    assert_eq!(output.folder, "@Forgotten Mod");
    assert_eq!(output.mods[0].copy, Copy::Mod);
    assert!(!output.mods[0].sign);
}

#[test]
fn a_release_takes_one_dialog_and_offers_old_folders() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    config.modsets.truncate(1);
    // The same PBO name in two mods, so the clash list has something to show.
    let mods = &config.modsets[0].outputs[0].mods;
    let twice = config.source(&mods[0].source);
    let other = config.source("1111111111");
    let file = twice.file_name().unwrap().to_owned();
    put(other.join("addons").join(&file), "pbo");
    let mut second = mods.last().unwrap().clone();
    second.name = "Second".into();
    second.source = "1111111111".into();
    second.copy = Copy::Pbos;
    config.modsets[0].outputs[0].mods.push(second);
    config.links.clear();
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);

    app.get_by_label("Build it");
    shot(&mut app, "overview-build");
    click(&mut app, "Mods");
    click(&mut app, "1 clash");
    shot(&mut app, "clashes");
    click(&mut app, "Close");

    click(&mut app, "Repositories");
    click(&mut app, "Coop");
    // Ticks wait for the release: nothing is linked yet.
    click(&mut app, "Include Main_Mods");
    shot(&mut app, "repo-waiting");
    assert!(!config.paths.repos.join("Coop/@Main_Mods").exists());
    click(&mut app, "Release");
    settle(&mut app);
    shot(&mut app, "release");
    click(&mut app, "Release Now");
    shot(&mut app, "releasing");
    let meta = config.paths.repos.join("Coop/.stepoff-repo/repo.json");
    wait("release", &mut app, || meta.is_file());
    settle(&mut app);
    // The release checks its own files.
    let start = Instant::now();
    while app.query_by_label("Cancel job").is_some() {
        assert!(start.elapsed() < Duration::from_secs(20), "check hangs");
        settle(&mut app);
    }
    shot(&mut app, "released");
    let saved = config::load(&folder).unwrap();
    let public = saved.modsets[0].outputs.iter();
    let public = public.filter(|output| output.active().next().is_some());
    assert_eq!(saved.links.len(), public.count());

    click(&mut app, "Overview");
    app.get_by_label("Set up a server");
    shot(&mut app, "overview-live");
    click(&mut app, "Coop");

    // Unticking also waits, and the next release takes the folder out.
    let link = config.paths.repos.join("Coop/@Main_Mods");
    assert!(link.is_dir());
    click(&mut app, "@Main_Mods");
    shot(&mut app, "repo-untick");
    click(&mut app, "Overview");
    shot(&mut app, "overview-waiting");
    click(&mut app, "Review release");
    assert!(link.is_dir());
    click(&mut app, "Release");
    click(&mut app, "Release Now");
    wait("second release", &mut app, || {
        fs::read_to_string(&meta).is_ok_and(|text| text.contains("\"revision\": 2"))
    });
    assert!(!link.exists() && config.paths.output.join("@Main_Mods").is_dir());

    // Without the modset its folders are nobody's, so Stepon offers to put them away.
    click(&mut app, "Mods");
    click(&mut app, "More");
    click(&mut app, "Remove modset");
    click(&mut app, "Remove Modset");
    let start = Instant::now();
    while app.query_by_label("Move Folders").is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "no question");
        settle(&mut app);
    }
    shot(&mut app, "leftovers");
    click(&mut app, "Move Folders");
    let old = config.paths.output.join("@Main_Mods");
    wait("retire", &mut app, || !old.exists());
    assert!(
        config
            .paths
            .output
            .join(".previous/.removed/@Main_Mods")
            .is_dir()
    );

    // A removed repository leaves the list and the settings, but its files are kept.
    click(&mut app, "Repositories");
    click(&mut app, "Coop");
    click(&mut app, "More");
    click(&mut app, "Remove repository");
    shot(&mut app, "repo-remove");
    click(&mut app, "Cancel");
    assert!(meta.is_file());
    click(&mut app, "More");
    click(&mut app, "Remove repository");
    click(&mut app, "Remove Repository");
    assert!(!config.paths.repos.join("Coop").exists());
    let kept = config.paths.repos.join(".removed/Coop");
    assert!(kept.join(".stepoff-repo/repo.json").is_file());
    settle(&mut app);
    assert!(app.query_by_label("Coop").is_none());
    shot(&mut app, "repo-removed");
}

#[test]
fn unlinked_mods_show_up_in_groups_and_events() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    put(config.paths.repos.join("Main/@Here/addons/a.pbo"), "a");
    let repo = config.repo_config_mut("Main");
    repo.addon_groups.push(config::AddonGroup {
        name: "Core".into(),
        mods: vec!["@Here".into(), "@Gone".into()],
        ..Default::default()
    });
    repo.events.push(config::RepoEvent {
        name: "Op".into(),
        groups: vec!["Core".into(), "Lost".into()],
        required: vec!["@Away".into()],
        ..Default::default()
    });
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    click(&mut app, "Repositories");
    click(&mut app, "Main");
    click(&mut app, "Events");
    click(&mut app, "Groups");
    shot(&mut app, "group-gone");
    click(&mut app, "@Gone");
    click(&mut app, "Back to events");
    shot(&mut app, "event-gone");
    click(&mut app, "Lost (gone)");
    let repo = config::load(&folder).unwrap().repo_config("Main");
    assert_eq!(repo.addon_groups[0].mods, ["@Here"]);
    assert_eq!(repo.events[0].groups, ["Core"]);

    // A rename reaches the event, and removing asks first.
    click(&mut app, "Groups");
    fill(&mut app, "Group name", "2");
    assert_ne!(
        app.get_by_label("Group name").value().as_deref(),
        Some("Core")
    );
    app.key_press(Key::Tab);
    settle(&mut app);
    let repo = config::load(&folder).unwrap().repo_config("Main");
    assert_eq!(repo.events[0].groups, [repo.addon_groups[0].name.clone()]);
    assert_ne!(repo.addon_groups[0].name, "Core");
    click(&mut app, "Remove group");
    shot(&mut app, "remove-group");
    click(&mut app, "Remove Group");
    let repo = config::load(&folder).unwrap().repo_config("Main");
    assert!(repo.addon_groups.is_empty() && repo.events[0].groups.is_empty());
}

#[test]
fn a_new_server_gets_a_place_when_none_is_configured() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    let mut config = server(home.path());
    // The Windows defaults leave it empty.
    config.paths.server_exe = Default::default();
    config::save(&folder, &config).unwrap();
    let mut app = start(&folder);
    click(&mut app, "Servers");
    click(&mut app, "New");
    for label in ["Continue", "Continue", "Review", "Save profile"] {
        click(&mut app, label);
    }
    let saved = config::load(&folder).unwrap();
    assert_eq!(saved.servers.len(), 1);
    // The configured keys folder stays, and tells where the server is.
    assert_eq!(saved.paths.server_keys, config.paths.server_keys);
    assert_eq!(
        saved.paths.server_exe.parent(),
        config.paths.server_keys.parent()
    );
    click(&mut app, "More");
    shot(&mut app, "menu-server");
    click(&mut app, "Server keys");
    shot(&mut app, "keys");
    click(&mut app, "Install Keys");
    let installed = config.paths.server_keys.join("Example.bikey");
    wait("keys", &mut app, || installed.exists());
}

#[test]
fn a_new_version_is_offered_unless_it_would_lose_ticks() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("app");
    config::save(&folder, &server(home.path())).unwrap();
    let mut app = start(&folder);
    app.set_size(vec2(1160.0, 640.0));
    settle(&mut app);
    let release = home.path().join("release.json");
    let asset = |name: &str| {
        format!("{{\"name\": \"{name}\", \"browser_download_url\": \"https://example.org\"}}")
    };
    put(
        &release,
        &format!(
            "{{\"tag_name\": \"v99.0.0\", \"html_url\": \"https://example.org\", \"assets\": [{}, {}]}}",
            asset("stepon-windows-x86_64.exe"),
            asset("stepon-linux-x86_64")
        ),
    );
    let path = release.display().to_string().replace('\\', "/");
    let address = format!("file:///{}", path.trim_start_matches('/'));
    let update = updates::find(&address).unwrap().unwrap();
    app.state_mut().offer_update(update);
    settle(&mut app);
    let off = |app: &Harness<App>| {
        let button = app.get_by_label("Update to 99.0.0");
        button.accesskit_node().is_disabled()
    };
    assert!(!off(&app));
    shot(&mut app, "update");
    click(&mut app, "Repositories");
    click(&mut app, "Include Main_Mods");
    assert!(off(&app));
    click(&mut app, "Include Main_Mods");
    assert!(!off(&app));
}
