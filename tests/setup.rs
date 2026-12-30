use std::{fs, net::UdpSocket};
use stepon::{
    arma_server,
    config::{Copy, Mod, Modset, Output, ServerProfile},
    server,
    setup::{self, Gameplay},
};

#[test]
fn discovery_prefers_the_workspace_and_keeps_it_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let c = setup::clean(root);
    for f in [&c.paths.server_exe, &c.paths.steamcmd] {
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, "fixture").unwrap();
    }
    fs::create_dir_all(&c.paths.workshop).unwrap();
    let found = setup::discover(root);
    assert_eq!(found.paths.server_exe, c.paths.server_exe);
    assert_eq!(found.paths.workshop, c.paths.workshop);
    assert_eq!(found.paths.steamcmd, c.paths.steamcmd);
    assert!(found.servers.is_empty() && found.links.is_empty() && found.modsets.is_empty());
    assert!(setup::storage(root).is_ok());
    assert!(setup::storage(&c.paths.server_exe).is_err());
    assert!(
        stepon::steamcmd::bootstrap(c.paths.steamcmd.parent().unwrap(), &Default::default())
            .is_err()
    );
    assert_eq!(fs::read_to_string(c.paths.steamcmd).unwrap(), "fixture");
}

#[test]
fn config_and_mission_import_never_overwrite_existing_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let exe = root.join("server");
    fs::write(&exe, "").unwrap();
    let mission = root.join("Operations.Altis.pbo");
    fs::write(&mission, "first").unwrap();
    setup::import_mission(&exe, &mission).unwrap();
    fs::write(&mission, "second").unwrap();
    assert!(setup::import_mission(&exe, &mission).is_err());
    assert_eq!(
        fs::read_to_string(setup::mission_dir(&exe).join("Operations.Altis.pbo")).unwrap(),
        "first"
    );
    let mut game = Gameplay::new("Co-op night");
    game.rotation = setup::missions(&exe);
    assert_eq!(game.rotation, ["Operations.Altis"]);
    game.password = "secret".into();
    let first = game.create(root, 2302).unwrap();
    assert_eq!(Gameplay::load(&first), Some(game.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(first.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    let external = game.render().unwrap() + "custom = true;\n";
    fs::write(&first, &external).unwrap();
    assert!(Gameplay::load(&first).is_none());
    assert_ne!(game.create(root, 2302).unwrap(), first);
    assert_eq!(fs::read_to_string(first).unwrap(), external);
    game.admin = "bad\"value".into();
    assert!(game.render().is_err());
}

#[test]
fn preflight_detects_a_busy_udp_port_and_missing_content() {
    let tmp = tempfile::tempdir().unwrap();
    let mut c = setup::clean(tmp.path());
    c.paths.server_exe = std::env::current_exe().unwrap();
    let socket = UdpSocket::bind(("0.0.0.0", 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut game = Gameplay::new("Demo");
    game.rotation.push("Absent.Altis".into());
    let p = ServerProfile {
        port: port.min(65530),
        config_file: game.create(tmp.path(), port).unwrap(),
        extra_mods: vec!["1234567".into()],
        ..Default::default()
    };
    let plan = arma_server::build_launch_plan(&c, &p);
    let r = setup::check(&c, &p, &plan, true);
    for message in [
        &format!("UDP {port} unavailable"),
        "Absent.Altis",
        "1234567",
    ] {
        assert!(
            r.blockers.iter().any(|b| b.contains(message)),
            "{:?}",
            r.blockers
        );
    }
    assert_eq!(
        setup::workshop_number(
            "https://steamcommunity.com/sharedfiles/filedetails/?id=1234567&l=en"
        ),
        Some("1234567")
    );
    for s in [
        "https://example.com/?id=1234567",
        "1234567/evil",
        "-1234567",
    ] {
        assert!(setup::workshop_number(s).is_none())
    }
}

#[test]
fn deployment_links_only_public_outputs_and_refuses_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let mut c = setup::clean(tmp.path());
    let mut m = Modset {
        name: "Pack".into(),
        outputs: vec![Output {
            folder: "@Pack".into(),
            server_only: false,
            mods: vec![Mod {
                name: "a".into(),
                source: "450814997".into(),
                copy: Copy::Pbos,
                into: String::new(),
                sign: false,
                group: String::new(),
                enabled: true,
                exclude: Vec::new(),
            }],
        }],
    };
    let mut private = m.outputs[0].clone();
    private.server_only = true;
    private.folder = "@internal".into();
    m.outputs.push(private);
    let selected = [m.name.clone()];
    c.modsets.push(m);
    let repo = c.paths.repos.join("Main");
    fs::create_dir_all(&repo).unwrap();
    let links = server::public_links(&c, "Main", &selected).unwrap();
    assert_eq!(links.len(), 1);
    let l = &links[0];
    assert_ne!(l.target, "@internal");
    let path = repo.join(&l.name);
    fs::create_dir_all(c.link_target(l)).unwrap();
    fs::create_dir_all(&path).unwrap();
    assert!(server::create_public_links(&c, "Main", &links).is_err());
    fs::remove_dir(path).unwrap();
    let mut invalid = l.clone();
    invalid.name = "../outside".into();
    assert!(server::create_public_links(&c, "Main", &[invalid]).is_err());
    #[cfg(unix)]
    {
        for _ in 0..2 {
            server::create_public_links(&c, "Main", &links).unwrap();
        }
        assert!(repo.join(&l.name).is_symlink());
        assert!(!repo.join("@internal").exists());
    }
}

#[test]
#[cfg(unix)]
fn steamcmd_detects_reported_failure_and_cancels_silent_processes() {
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };
    let home = tempfile::tempdir().unwrap();
    let mut c = setup::clean(home.path());
    c.paths.steamcmd = home.path().join("mock");
    let run = |script: &str, cancel: &AtomicBool| {
        fs::write(&c.paths.steamcmd, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&c.paths.steamcmd, fs::Permissions::from_mode(0o700)).unwrap();
        stepon::steamcmd::update_server(&c, cancel, &|_| {})
    };
    let cancel = AtomicBool::new(false);
    assert!(run("echo 'ERROR! Download failed' >&2", &cancel).is_err());
    let start = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            cancel.store(true, Ordering::Relaxed);
        });
        assert!(
            run("exec sleep 12", &cancel)
                .unwrap_err()
                .contains("cancelled")
        );
    });
    assert!(start.elapsed() < Duration::from_secs(8));
}
