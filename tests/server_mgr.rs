use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicBool},
    thread,
    time::Duration,
};

use stepon::{
    a2s,
    arma_server::{self, RptTailer, ServerManager, ServerStatus},
    cli,
    config::{self, AddonGroup, Config, Copy, Mod, Modset, Output, RepoEvent, ServerProfile},
    rcon, single_instance,
    steamcmd::{self, SteamProgress},
    webhook,
    window_state::{self, WindowState},
};

fn put(path: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn write_mock_script(path: &Path, unix_body: &str, win_body: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let _ = unix_body;
        let path = path.with_extension("cmd");
        put(&path, win_body);
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = win_body;
        let path = path.with_extension("sh");
        put(&path, unix_body);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[test]
fn launch_plan_resolves_event_groups_regular_and_server_mods() {
    let home = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.paths.repos = home.path().join("Repos");
    config.paths.output = home.path().join("Repos/Mods");
    config.paths.server_mods = home.path().join("ServerMods");
    config.paths.sources = home.path().join("Source");
    config.paths.workshop = home.path().join("Workshop");
    config.paths.server_exe = home.path().join("server/arma3server_x64");

    fs::create_dir_all(config.paths.repos.join("Main/@ace")).unwrap();
    fs::create_dir_all(config.paths.repos.join("Main/@Main_Mods")).unwrap();
    fs::create_dir_all(config.paths.repos.join("Main/Main_Optional/@HMD")).unwrap();
    fs::create_dir_all(config.paths.server_mods.join("@ALiVE_Server")).unwrap();

    let rc = config.repo_config_mut("Main");
    rc.addon_groups = vec![AddonGroup {
        name: "Core".into(),
        description: String::new(),
        mods: vec!["@ace".into()],
    }];
    rc.events = vec![RepoEvent {
        name: "MainOp".into(),
        description: String::new(),
        groups: vec!["Core".into()],
        required: vec!["@Main_Mods".into()],
        optional_default_on: vec!["Main_Optional/@HMD".into()],
        optional: vec![],
        server: String::new(),
    }];

    let profile = ServerProfile {
        name: "Main Server".into(),
        port: 2302,
        profile_name: "Main".into(),
        profiles_dir: home.path().join("profiles"),
        config_file: home.path().join("server.cfg"),
        basic_cfg: home.path().join("basic.cfg"),
        repository: "Main".into(),
        event: "MainOp".into(),
        include_default_optionals: true,
        extra_mods: vec!["@ace".into()], // duplicate should be deduplicated
        server_mods: vec!["@ALiVE_Server".into()],
        auto_init: true,
        enable_ht: true,
        limit_fps: 60,
        extra_args: "-netlog \"-ranking=my log.txt\"".into(),
        ..Default::default()
    };

    let plan = arma_server::build_launch_plan(&config, &profile);
    assert_eq!(plan.regular_mods.len(), 3);
    assert_eq!(plan.server_mods.len(), 1);
    assert!(plan.server_mods[0].ends_with("@ALiVE_Server"));
    assert!(plan.args.contains(&"-port=2302".to_owned()));
    assert!(plan.args.contains(&"-autoInit".to_owned()));
    assert!(plan.args.contains(&"-enableHT".to_owned()));
    assert!(plan.args.contains(&"-limitFPS=60".to_owned()));
    assert!(plan.args.contains(&"-netlog".to_owned()));
    assert!(plan.args.contains(&"-ranking=my log.txt".to_owned()));
    assert!(plan.args.iter().any(|a| a.starts_with("-mod=")));
    assert!(plan.args.iter().any(|a| a.starts_with("-serverMod=")));
}

#[test]
fn server_manager_starts_stops_and_tails_rpt() {
    let home = tempfile::tempdir().unwrap();
    let mock_server = write_mock_script(
        &home.path().join("mock_arma_server"),
        "#!/bin/sh\nsleep 10\n",
        "@echo off\r\nping 127.0.0.1 -n 11 >nul\r\n",
    );
    let profiles_dir = home.path().join("profiles");
    fs::create_dir_all(&profiles_dir).unwrap();
    let rpt_file = profiles_dir.join("arma3server_x64_2026-12-30.rpt");
    put(&rpt_file, "Line 1: Dedicated host created.\n");

    let mut config = Config::default();
    config.paths.server_exe = mock_server;
    config.servers = vec![ServerProfile {
        name: "TestServer".into(),
        profiles_dir: profiles_dir.clone(),
        ..Default::default()
    }];

    let mut mgr = ServerManager::default();
    let pid = mgr.start(&config, &config.servers[0]).unwrap();
    assert!(pid > 0);
    assert_eq!(mgr.running_count(), 1);
    assert!(matches!(
        mgr.status("TestServer"),
        ServerStatus::Running { .. }
    ));

    // Poll tails the RPT file incrementally.
    mgr.poll(&config, Some("TestServer"));
    assert_eq!(
        mgr.rpt_tailer("TestServer").unwrap().lines.back().unwrap(),
        "Line 1: Dedicated host created."
    );
    fs::OpenOptions::new()
        .append(true)
        .open(&rpt_file)
        .and_then(|mut f| std::io::Write::write_all(&mut f, b"Line 2: Mission read.\n"))
        .unwrap();
    mgr.poll(&config, Some("TestServer"));
    assert_eq!(mgr.rpt_tailer("TestServer").unwrap().lines.len(), 2);

    mgr.stop("TestServer").unwrap();
    assert_eq!(mgr.running_count(), 0);
    assert_eq!(mgr.status("TestServer"), ServerStatus::Stopped);

    // Direct RptTailer test when a newer file appears
    let mut tailer = RptTailer::default();
    tailer.refresh(std::slice::from_ref(&profiles_dir));
    assert_eq!(tailer.lines.len(), 2);
    thread::sleep(Duration::from_millis(20));
    let newer = profiles_dir.join("arma3server_x64_newer.rpt");
    put(&newer, "Fresh boot\n");
    tailer.refresh(std::slice::from_ref(&profiles_dir));
    assert_eq!(tailer.active_file.as_deref(), Some(newer.as_path()));
    assert_eq!(tailer.lines.back().unwrap(), "Fresh boot");
}

#[test]
fn steamcmd_updates_workshop_and_server_with_streaming_progress() {
    let home = tempfile::tempdir().unwrap();
    let mock_steam = write_mock_script(
        &home.path().join("mock_steamcmd"),
        "#!/bin/sh\necho 'Connecting anonymously...'\necho 'Success. Downloaded item 1000001'\necho 'Success. Downloaded item 1000002'\n",
        "@echo off\r\necho Connecting anonymously...\r\necho Success. Downloaded item 1000001\r\necho Success. Downloaded item 1000002\r\n",
    );

    let mut config = Config::default();
    config.paths.steamcmd = mock_steam;
    config.paths.server_exe = home.path().join("arma_srv/arma3server_x64");
    fs::create_dir_all(home.path().join("arma_srv")).unwrap();

    let args = steamcmd::workshop_args("anonymous", &["1000001".into(), "1000002".into()]);
    assert_eq!(
        args,
        [
            "+login",
            "anonymous",
            "+workshop_download_item",
            "107410",
            "1000001",
            "validate",
            "+workshop_download_item",
            "107410",
            "1000002",
            "validate",
            "+quit"
        ]
    );

    let cancel = AtomicBool::new(false);
    let logs = Mutex::new(Vec::new());
    let progress = Mutex::new(Vec::new());
    let updated = steamcmd::update_workshop(
        &config,
        &["1000001".into(), "1000002".into()],
        &cancel,
        &|p| match p {
            SteamProgress::At(d, t) => progress.lock().unwrap().push((d, t)),
            SteamProgress::Log(line) => logs.lock().unwrap().push(line),
        },
    )
    .unwrap();
    assert_eq!(updated, 2);
    assert_eq!(*progress.lock().unwrap(), [(1, 2), (2, 2)]);
    assert!(
        logs.lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("Downloaded item 1000002"))
    );

    steamcmd::update_server(&config, &cancel, &|_| ()).unwrap();
}

#[test]
fn server_manager_blocks_missing_mods_and_regular_server_overlap() {
    let home = tempfile::tempdir().unwrap();
    let mock_server = write_mock_script(
        &home.path().join("mock_srv"),
        "#!/bin/sh\nsleep 1\n",
        "@echo off\r\nexit /b 0\r\n",
    );
    let mut config = Config::default();
    config.paths.repos = home.path().join("Repos");
    config.paths.output = home.path().join("Repos/Mods");
    config.paths.server_mods = home.path().join("ServerMods");
    config.paths.server_exe = mock_server;
    fs::create_dir_all(config.paths.output.join("@Main_Mods")).unwrap();
    fs::create_dir_all(config.paths.server_mods.join("@Main_Mods")).unwrap();

    let mut mgr = ServerManager::default();
    let overlap_profile = ServerProfile {
        name: "Overlap".into(),
        extra_mods: vec!["@Main_Mods".into()],
        server_mods: vec!["@Main_Mods".into()],
        ..Default::default()
    };
    let plan = arma_server::build_launch_plan(&config, &overlap_profile);
    assert_eq!(plan.overlaps, ["@Main_Mods"]);
    let err = mgr.start(&config, &overlap_profile).unwrap_err();
    assert!(err.contains("both -mod and -serverMod"), "{err}");

    let missing_profile = ServerProfile {
        name: "Missing".into(),
        server_mods: vec!["@NonExistentServerMod".into()],
        ..Default::default()
    };
    let err = mgr.start(&config, &missing_profile).unwrap_err();
    assert!(err.contains("@NonExistentServerMod"), "{err}");
}

#[test]
fn a2s_query_handles_steam_challenge_and_parses_players() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = server_sock.local_addr().unwrap();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let handle = thread::spawn(move || {
        let mut buf = [0u8; 256];
        let (_, client) = server_sock.recv_from(&mut buf).unwrap();
        // Send challenge (0x41 + 4 bytes)
        let challenge = [0xff, 0xff, 0xff, 0xff, 0x41, 0x11, 0x22, 0x33, 0x44];
        server_sock.send_to(&challenge, client).unwrap();

        let (len, client) = server_sock.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[len - 4..len], &[0x11, 0x22, 0x33, 0x44]);

        // Send valid A2S_INFO response
        let mut reply = vec![0xff, 0xff, 0xff, 0xff, b'I', 17];
        reply.extend_from_slice(b"Example Unit Main\0");
        reply.extend_from_slice(b"Altis\0");
        reply.extend_from_slice(b"arma3\0");
        reply.extend_from_slice(b"Co40 Operation Stepon\0");
        reply.extend_from_slice(&10741u16.to_le_bytes()); // app_id
        reply.push(28); // players
        reply.push(64); // max_players
        server_sock.send_to(&reply, client).unwrap();
    });

    let info = a2s::query_addr(addr).expect("parsed A2S_INFO");
    handle.join().unwrap();
    assert_eq!(info.name, "Example Unit Main");
    assert_eq!(info.map, "Altis");
    assert_eq!(info.mission, "Co40 Operation Stepon");
    assert_eq!(info.players, 28);
    assert_eq!(info.max_players, 64);
}

#[test]
fn headless_cli_builds_syncs_keys_publishes_and_checks_repo() {
    let home = tempfile::tempdir().unwrap();
    let cfg_dir = home.path().join("cfg");
    let mut cfg = Config::default();
    cfg.paths.workshop = home.path().join("workshop");
    cfg.paths.sources = home.path().join("sources");
    cfg.paths.repos = home.path().join("Repos");
    cfg.paths.output = home.path().join("Repos/Mods");
    cfg.paths.server_mods = home.path().join("ServerMods");
    cfg.paths.server_keys = home.path().join("server_keys");
    cfg.paths.game_keys = home.path().join("game_keys");
    cfg.paths.repo_key.clear();
    fs::create_dir_all(&cfg.paths.server_keys).unwrap();
    fs::create_dir_all(&cfg.paths.game_keys).unwrap();
    put(cfg.paths.game_keys.join("a3.bikey"), "a3");
    put(home.path().join("workshop/1000001/addons/mod.pbo"), "pbo");
    put(home.path().join("workshop/1000001/keys/m.bikey"), "mkey");
    put(cfg.paths.repos.join("Main/@Test_Set/Addons/mod.pbo"), "pbo");

    cfg.modsets = vec![Modset {
        name: "Test_Set".into(),
        outputs: vec![Output {
            folder: "@Test_Set".into(),
            server_only: false,
            mods: vec![Mod {
                name: "Test".into(),
                source: "1000001".into(),
                copy: Copy::Addons,
                into: String::new(),
                sign: false,
                group: String::new(),
                enabled: true,
                exclude: Vec::new(),
            }],
        }],
    }];
    cfg.links.clear();
    config::save(&cfg_dir, &cfg).unwrap();

    let req = cli::parse([
        OsString::from("--config-dir"),
        cfg_dir.as_os_str().to_os_string(),
        OsString::from("--build"),
        OsString::from("Test_Set"),
        OsString::from("--sync-keys"),
        OsString::from("--publish"),
        OsString::from("Main"),
        OsString::from("--note"),
        OsString::from("Nightly CLI run"),
        OsString::from("--check-repo"),
        OsString::from("Main"),
    ]);
    assert!(req.is_headless());
    let summary = cli::run(&req).unwrap();
    assert_eq!(summary.len(), 4);
    assert!(cfg.paths.output.join("@Test_Set/Addons/mod.pbo").is_file());
    assert!(cfg.paths.server_keys.join("m.bikey").is_file());
    assert!(
        cfg.paths
            .repos
            .join("Main/.stepoff-repo/repo.json")
            .is_file()
    );

    // Window state round-trip
    let ws = WindowState {
        width: 1440.0,
        height: 900.0,
        x: Some(120.0),
        y: Some(80.0),
        maximized: false,
    };
    window_state::save(&cfg_dir, &ws);
    assert_eq!(window_state::load(&cfg_dir), ws);
}

#[test]
fn headless_clients_port_conflicts_rename_and_build_interlock() {
    let home = tempfile::tempdir().unwrap();
    let mock_server = write_mock_script(
        &home.path().join("mock_hc_srv"),
        "#!/bin/sh\nsleep 15\n",
        "@echo off\r\nping 127.0.0.1 -n 16 >nul\r\n",
    );
    let mut config = Config::default();
    config.paths.repos = home.path().join("Repos");
    config.paths.output = home.path().join("Repos/Mods");
    config.paths.server_mods = home.path().join("ServerMods");
    config.paths.server_exe = mock_server;
    fs::create_dir_all(config.paths.output.join("@Main_Mods")).unwrap();
    fs::create_dir_all(config.paths.server_mods.join("@ALiVE")).unwrap();

    let p1 = ServerProfile {
        name: "Main".into(),
        port: 2302,
        extra_mods: vec!["@Main_Mods".into()],
        server_mods: vec!["@ALiVE".into()],
        headless_clients: 2,
        hc_password: "hcpass".into(),
        ..Default::default()
    };
    let p2 = ServerProfile {
        name: "OverlapPort".into(),
        port: 2305, // overlaps 2302..=2307!
        ..Default::default()
    };
    let p3 = ServerProfile {
        name: "CleanPort".into(),
        port: 2312,
        ..Default::default()
    };
    let conflicts = arma_server::port_conflicts(&[p1.clone(), p2, p3]);
    assert_eq!(conflicts["Main"], ["OverlapPort"]);
    assert!(!conflicts.contains_key("CleanPort"));

    // HC launch plan must include -client, -connect, -port, -password, -mod= and NEVER -serverMod=
    let hc_plan = arma_server::build_hc_launch_plan(&config, &p1, 0);
    assert!(hc_plan.args.contains(&"-client".to_owned()));
    assert!(hc_plan.args.contains(&"-connect=127.0.0.1".to_owned()));
    assert!(hc_plan.args.contains(&"-port=2302".to_owned()));
    assert!(hc_plan.args.contains(&"-password=hcpass".to_owned()));
    assert!(hc_plan.args.iter().any(|a| a.starts_with("-mod=")));
    assert!(!hc_plan.args.iter().any(|a| a.starts_with("-serverMod=")));

    config.servers = vec![p1.clone()];
    let mut mgr = ServerManager::default();
    mgr.start(&config, &p1).unwrap();
    assert_eq!(mgr.hc_counts("Main"), (2, 2));

    // Renaming a running server keeps tracking intact.
    mgr.rename("Main", "MainRenamed");
    config.servers[0].name = "MainRenamed".into();
    assert!(matches!(
        mgr.status("MainRenamed"),
        ServerStatus::Running { .. }
    ));
    assert_eq!(mgr.hc_counts("MainRenamed"), (2, 2));

    // Build interlock detects that MainRenamed uses @Main_Mods.
    let modset = Modset {
        name: "Main_Mods".into(),
        outputs: vec![Output {
            folder: "@Main_Mods".into(),
            server_only: false,
            mods: vec![],
        }],
    };
    assert_eq!(
        mgr.conflicts_with_modset(&config, &modset, None),
        ["MainRenamed"]
    );

    mgr.stop_all();
    assert_eq!(mgr.running_count(), 0);
    assert_eq!(mgr.hc_counts("MainRenamed"), (0, 0));
}

#[test]
fn rcon_login_multipacket_and_server_msg_ack() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = server_sock.local_addr().unwrap();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let handle = thread::spawn(move || {
        let mut buf = [0u8; 512];
        // 1. Expect login packet
        let (n, client) = server_sock.recv_from(&mut buf).unwrap();
        let payload = rcon::decode_packet(&buf[..n]).expect("valid login CRC");
        assert_eq!(payload[0], 0x00);
        assert_eq!(&payload[1..], b"secret123");
        server_sock
            .send_to(&rcon::encode_packet(&[0x00, 0x01]), client)
            .unwrap();

        // 2. Expect command packet "players"
        let (n, client) = server_sock.recv_from(&mut buf).unwrap();
        let payload = rcon::decode_packet(&buf[..n]).expect("valid cmd CRC");
        assert_eq!(payload[0], 0x01);
        let seq = payload[1];
        assert_eq!(&payload[2..], b"players");

        // Send a server message (0x02) first, then a 2-part multi-packet response.
        server_sock
            .send_to(&rcon::encode_packet(&[0x02, 7, b'h', b'i']), client)
            .unwrap();
        let (n, _) = server_sock.recv_from(&mut buf).unwrap();
        assert_eq!(rcon::decode_packet(&buf[..n]).unwrap(), &[0x02, 7]);

        let mut p0 = vec![0x01, seq, 0x00, 2, 0];
        p0.extend_from_slice(b"Players on server:\n");
        let mut p1 = vec![0x01, seq, 0x00, 2, 1];
        p1.extend_from_slice(b"0  127.0.0.1:2304  Pek");
        server_sock
            .send_to(&rcon::encode_packet(&p0), client)
            .unwrap();
        server_sock
            .send_to(&rcon::encode_packet(&p1), client)
            .unwrap();
    });

    let reply = rcon::send_command(addr, "secret123", "players").unwrap();
    handle.join().unwrap();
    assert!(reply.contains("Players on server:"), "{reply}");
    assert!(reply.contains("Pek"), "{reply}");
}

#[test]
fn webhook_http_post_single_instance_and_steamcmd_dir() {
    // 1. Local HTTP webhook receiver
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).into_owned();
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        req
    });

    let payload = webhook::build_crash_payload("Main Server", Some(1), true);
    webhook::post_json(&format!("http://{addr}/hook"), &payload).unwrap();
    let received = server_handle.join().unwrap();
    assert!(received.starts_with("POST /hook HTTP/1.1"));
    assert!(received.contains("Server Alert: Main Server"));

    // 2. Single-instance GUI lock
    let tmp = tempfile::tempdir().unwrap();
    let lock1 = single_instance::acquire(tmp.path())
        .unwrap()
        .expect("first lock succeeds");
    assert!(single_instance::acquire(tmp.path()).unwrap().is_none());
    drop(lock1);
    assert!(single_instance::acquire(tmp.path()).unwrap().is_some());

    // 3. SteamCMD workshop_install_dir resolution
    let ws = Path::new("/srv/steam/steamapps/workshop/content/107410");
    assert_eq!(
        steamcmd::workshop_install_dir(ws),
        Some(PathBuf::from("/srv/steam"))
    );
    let args = steamcmd::workshop_args_with_dir(
        Some(Path::new("/srv/steam")),
        "myuser",
        &["450814997".into()],
    );
    assert_eq!(args[0], "+force_install_dir");
    assert_eq!(args[1], "/srv/steam");
    assert_eq!(args[2], "+login");
    assert_eq!(args[3], "myuser");
}
