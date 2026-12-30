use std::{collections::HashMap, fs, io::Read, path::Path, sync::atomic::AtomicBool};

use fastcdc::v2020::StreamCDC;
use flate2::read::GzDecoder;
use stepon::{
    config::{AddonGroup, Config, LaunchOptions, RepoAuth, RepoEvent, ServerEntry},
    repo::{
        self, AUTOCONFIG_FILE, AutoConfig, ChangelogsDoc, EventsDoc, META_DIR, Manifest, RepoMeta,
        StepoffUnitBundle,
    },
};

fn put(path: impl AsRef<Path>, bytes: &[u8]) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Deterministic pseudo-random bytes (xorshift64*) so FastCDC finds natural cut points.
fn pseudo_random(len: usize, mut seed: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let val = seed.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes();
        let take = (len - out.len()).min(8);
        out.extend_from_slice(&val[..take]);
    }
    out
}

fn setup_repo(home: &Path) -> Config {
    let mut config = Config::default();
    config.paths.workshop = home.join("workshop");
    config.paths.sources = home.join("source");
    config.paths.repos = home.join("Repos");
    config.paths.output = home.join("Repos/Mods");
    config.paths.server_mods = home.join("ServerMods");
    config.paths.server_keys = home.join("server_keys");
    config.paths.game_keys = home.join("game_keys");
    config.paths.repo_key = home.join("keys/stepoff-repo.key");
    fs::create_dir_all(config.paths.repos.join("Main")).unwrap();
    config
}

#[test]
fn publishes_signs_checks_and_tracks_changelogs() {
    let home = tempfile::tempdir().unwrap();
    let mut config = setup_repo(home.path());
    let pub_hex = repo::generate_signing_key(&config.paths.repo_key).unwrap();
    assert_eq!(pub_hex.len(), 64);
    assert!(config.paths.repo_key.with_extension("pub").is_file());

    let main_dir = config.paths.repos.join("Main");
    put(main_dir.join("@Main_Mods/Addons/a.pbo"), b"alpha-v1");
    put(main_dir.join("@Main_Mods/Addons/b.pbo"), b"bravo-v1");
    put(
        main_dir.join("Main_Optional/@HMD/addons/hmd.pbo"),
        b"hmd-v1",
    );

    let rc = config.repo_config_mut("Main");
    rc.base_url = "https://mods.example.org/Main/".into();
    rc.mirrors = vec!["https://mirror.example.org/Main/".into()];
    rc.max_connections = 8;
    rc.default_event = "Saturday Op".into();
    rc.auth = Some(RepoAuth {
        kind: "basic".into(),
        username: "player".into(),
        password: "secret".into(),
        token: String::new(),
    });
    rc.launch_options = LaunchOptions {
        extra_params: vec!["-noSplash".into(), "-skipIntro".into()],
        enable_ht: true,
        huge_pages: false,
        file_patching: false,
        malloc: String::new(),
    };
    rc.extra_local = vec!["userconfig".into()];
    rc.servers = vec![ServerEntry {
        name: "Main Server".into(),
        host: "arma.example.org".into(),
        port: 2302,
        password: "super-secret-password".into(),
        event: "Saturday Op".into(),
        teamspeak_url: "ts3server://ts.example.org".into(),
    }];
    rc.addon_groups = vec![AddonGroup {
        name: "Core".into(),
        description: "Base mods".into(),
        mods: vec!["@Main_Mods".into()],
    }];
    rc.events = vec![RepoEvent {
        name: "Saturday Op".into(),
        description: "Weekly mission".into(),
        groups: vec!["Core".into()],
        required: vec![],
        optional_default_on: vec!["Main_Optional/@HMD".into()],
        optional: vec![],
        server: "Main Server".into(),
    }];
    config.validate().unwrap();
    assert_eq!(
        config
            .repo_config("Main")
            .resolve_event_mods("Saturday Op", false),
        ["@Main_Mods"]
    );
    assert_eq!(
        config
            .repo_config("Main")
            .resolve_event_mods("Saturday Op", true),
        ["@Main_Mods", "Main_Optional/@HMD"]
    );

    let cancel = AtomicBool::new(false);
    let rev1 = repo::publish(&config, "Main", "Initial publish", &cancel, &|_| ()).unwrap();
    assert_eq!(rev1.revision, 1);
    assert_eq!(rev1.total_files, 3);
    assert_eq!(rev1.hashed_files, 3);
    assert_eq!(rev1.reused_files, 0);
    assert!(rev1.signed);
    assert_eq!(rev1.public_key.as_deref(), Some(pub_hex.as_str()));

    let check1 = repo::check(&config, "Main", true, &cancel, &|_| ()).unwrap();
    assert!(check1.ok(), "issues: {:?}", check1.issues);
    assert_eq!(check1.signature_ok, Some(true));
    assert_eq!(check1.checked_files, 3);

    // Inspect autoconfig.json, standalone .sorepo export, events.json & repo.json
    let meta_dir = main_dir.join(META_DIR);
    let meta: RepoMeta =
        serde_json::from_slice(&fs::read(meta_dir.join("repo.json")).unwrap()).unwrap();
    assert_eq!(meta.base_url, "https://mods.example.org/Main");
    assert_eq!(meta.mirrors, ["https://mirror.example.org/Main"]);
    assert_eq!(meta.max_connections, 8);
    assert_eq!(meta.default_event, "Saturday Op");

    let auto: AutoConfig =
        serde_json::from_slice(&fs::read(meta_dir.join(AUTOCONFIG_FILE)).unwrap()).unwrap();
    assert_eq!(
        auto.repo_url,
        "https://mods.example.org/Main/.stepoff-repo/repo.json"
    );
    assert_eq!(auto.default_event, "Saturday Op");
    assert_eq!(
        auto.launch_options.extra_params,
        ["-noSplash", "-skipIntro"]
    );
    assert_eq!(auto.servers[0].event, "Saturday Op");
    assert_eq!(auto.auth.as_ref().unwrap().kind, "basic");

    let sorepo_path = home.path().join("Main.sorepo");
    repo::export_sorepo(&config, "Main", &sorepo_path).unwrap();
    let exported: AutoConfig = serde_json::from_slice(&fs::read(&sorepo_path).unwrap()).unwrap();
    assert_eq!(exported.repo_url, auto.repo_url);
    assert_eq!(exported.public_key.as_deref(), Some(pub_hex.as_str()));

    // Export Stepoff v0.8.1 `.stepoff` unit onboarding bundle and verify exact camelCase schema
    // and that passwords are never leaked into the bundle.
    let bundle_path = home.path().join("ExampleUnit.stepoff");
    repo::export_stepoff_bundle(&config, "Example Unit", Some("Main"), &bundle_path).unwrap();
    let bundle_text = fs::read_to_string(&bundle_path).unwrap();
    assert!(
        !bundle_text.contains("super-secret-password"),
        "passwords must never be exported in .stepoff bundles"
    );
    assert!(bundle_text.contains("\"teamspeakUrl\""));
    let bundle: StepoffUnitBundle = serde_json::from_str(&bundle_text).unwrap();
    assert_eq!(bundle.version, 1);
    assert_eq!(bundle.name, "Example Unit");
    assert_eq!(bundle.repositories.len(), 1);
    assert_eq!(
        bundle.repositories[0].url,
        "https://mods.example.org/Main/.stepoff-repo/autoconfig.json"
    );
    assert_eq!(
        bundle.repositories[0].modset.as_deref(),
        Some("Saturday Op")
    );
    assert_eq!(
        bundle.servers[0].teamspeak_url.as_deref(),
        Some("ts3server://ts.example.org")
    );

    let events: EventsDoc =
        serde_json::from_slice(&fs::read(meta_dir.join("events.json")).unwrap()).unwrap();
    assert_eq!(events.default_event, "Saturday Op");
    assert_eq!(events.addon_groups.len(), 1);
    assert_eq!(events.addon_groups[0].mods, ["@Main_Mods"]);
    assert_eq!(events.events.len(), 1);
    assert_eq!(events.events[0].groups, ["Core"]);
    assert_eq!(events.events[0].optional_default_on, ["Main_Optional/@HMD"]);

    // Update 1 file only; the other 2 must be reused from the hash cache.
    put(main_dir.join("@Main_Mods/Addons/a.pbo"), b"alpha-v2-longer");
    let rev2 = repo::publish(&config, "Main", "Updated a.pbo", &cancel, &|_| ()).unwrap();
    assert_eq!(rev2.revision, 2);
    assert_eq!(rev2.hashed_files, 1);
    assert_eq!(rev2.reused_files, 2);

    let changelogs: ChangelogsDoc =
        serde_json::from_slice(&fs::read(meta_dir.join("changelogs.json")).unwrap()).unwrap();
    assert_eq!(changelogs.entries.len(), 2);
    assert_eq!(changelogs.entries[0].revision, 2);
    assert_eq!(changelogs.entries[0].note, "Updated a.pbo");
    assert_eq!(changelogs.entries[0].updated_files, 1);
    assert_eq!(changelogs.entries[0].updated_mods, ["@Main_Mods"]);

    // Tamper with a mod file -> check must catch BLAKE3 mismatch.
    put(main_dir.join("@Main_Mods/Addons/b.pbo"), b"corrupt!");
    let bad_file = repo::check(&config, "Main", true, &cancel, &|_| ()).unwrap();
    assert!(!bad_file.ok());
    assert!(bad_file.issues.iter().any(|issue| issue.contains("b.pbo")));

    // Restore file, then tamper with repo.json -> check must catch Ed25519 signature failure.
    put(main_dir.join("@Main_Mods/Addons/b.pbo"), b"bravo-v1");
    let mut raw_meta = fs::read_to_string(meta_dir.join("repo.json")).unwrap();
    raw_meta.push(' ');
    fs::write(meta_dir.join("repo.json"), raw_meta).unwrap();
    let bad_sig = repo::check(&config, "Main", false, &cancel, &|_| ()).unwrap();
    assert!(!bad_sig.ok());
    assert_eq!(bad_sig.signature_ok, Some(false));
}

#[test]
fn fastcdc_delta_reconstructs_repacked_pbo_with_minimal_download() {
    let home = tempfile::tempdir().unwrap();
    let config = setup_repo(home.path());
    let pub_hex = repo::generate_signing_key(&config.paths.repo_key).unwrap();
    let main_dir = config.paths.repos.join("Main");

    // 6 MiB PBO v1 (exceeds the 2 MiB chunking threshold).
    let v1_bytes = pseudo_random(6 * 1024 * 1024, 0x1234_5678_9abc_def0);
    let server_pbo = main_dir.join("@Main_Mods/Addons/island.pbo");
    put(&server_pbo, &v1_bytes);

    let cancel = AtomicBool::new(false);
    let pub1 = repo::publish(&config, "Main", "v1", &cancel, &|_| ()).unwrap();
    assert_eq!(pub1.chunked_files, 1);

    // Client keeps a local copy of v1.
    let client_old = home.path().join("client_old.pbo");
    fs::write(&client_old, &v1_bytes).unwrap();

    // Server "repacks" the PBO: insert 32 KiB at offset 128 KiB (shifting the remaining ~5.87 MiB!)
    // and replace 16 KiB near the end.
    let mut v2_bytes = Vec::with_capacity(v1_bytes.len() + 32 * 1024);
    v2_bytes.extend_from_slice(&v1_bytes[..128 * 1024]);
    v2_bytes.extend_from_slice(&pseudo_random(32 * 1024, 0xfeed_face_cafe_babe));
    v2_bytes.extend_from_slice(&v1_bytes[128 * 1024..]);
    let patch_pos = v2_bytes.len() - 256 * 1024;
    let patch = pseudo_random(16 * 1024, 0xdead_beef_1111_2222);
    v2_bytes[patch_pos..patch_pos + patch.len()].copy_from_slice(&patch);
    put(&server_pbo, &v2_bytes);

    let pub2 = repo::publish(&config, "Main", "v2 repacked", &cancel, &|_| ()).unwrap();
    assert_eq!(pub2.revision, 2);
    assert_eq!(pub2.chunked_files, 1);

    // --- Simulate Stepoff client sync ---
    let meta_dir = main_dir.join(META_DIR);
    let repo_raw = fs::read(meta_dir.join("repo.json")).unwrap();
    let sig_hex = fs::read_to_string(meta_dir.join("repo.sig")).unwrap();
    repo::verify_signature(&repo_raw, &sig_hex, &pub_hex).unwrap();
    let meta: RepoMeta = serde_json::from_slice(&repo_raw).unwrap();

    // Fetch & verify gzipped manifest.
    let gz_raw = fs::read(meta_dir.join(&meta.manifest.gzip)).unwrap();
    assert_eq!(
        blake3::hash(&gz_raw).to_hex().as_str(),
        meta.manifest.gzip_blake3
    );
    let mut manifest_raw = Vec::new();
    GzDecoder::new(gz_raw.as_slice())
        .read_to_end(&mut manifest_raw)
        .unwrap();
    assert_eq!(
        blake3::hash(&manifest_raw).to_hex().as_str(),
        meta.manifest.blake3
    );
    let manifest: Manifest = serde_json::from_slice(&manifest_raw).unwrap();
    let entry = &manifest.files[0];
    let chunks_hash = entry.chunks_blake3.as_ref().expect("large PBO is chunked");

    // Fetch & verify binary FastCDC chunk map.
    let chunks_raw = fs::read(meta_dir.join(format!("chunks/{}.chunks", entry.blake3))).unwrap();
    assert_eq!(blake3::hash(&chunks_raw).to_hex().as_str(), chunks_hash);
    let server_chunks = repo::decode_chunks(&chunks_raw).unwrap();

    // Index the client's local outdated PBO using the exact FastCDC params from repo.json.
    let mut local_index: HashMap<[u8; 32], (usize, usize)> = HashMap::new();
    let local_file = fs::File::open(&client_old).unwrap();
    for chunk in StreamCDC::new(
        local_file,
        meta.chunks.min_size as usize,
        meta.chunks.avg_size as usize,
        meta.chunks.max_size as usize,
    ) {
        let chunk = chunk.unwrap();
        let digest = *blake3::hash(&chunk.data).as_bytes();
        local_index.insert(digest, (chunk.offset as usize, chunk.length));
    }

    // Reconstruct v2 from local matching chunks + simulated HTTP Range fetches for misses.
    let mut reconstructed = Vec::with_capacity(entry.size as usize);
    let mut server_offset = 0usize;
    let mut downloaded_bytes = 0usize;
    for chunk in &server_chunks {
        let len = chunk.length as usize;
        if let Some(&(local_off, local_len)) = local_index.get(&chunk.blake3)
            && local_len == len
        {
            reconstructed.extend_from_slice(&v1_bytes[local_off..local_off + local_len]);
        } else {
            // HTTP Range: bytes=server_offset..(server_offset + len - 1)
            reconstructed.extend_from_slice(&v2_bytes[server_offset..server_offset + len]);
            downloaded_bytes += len;
        }
        server_offset += len;
    }

    assert_eq!(reconstructed.len(), v2_bytes.len());
    assert_eq!(reconstructed, v2_bytes);
    assert_eq!(blake3::hash(&reconstructed).to_hex().as_str(), entry.blake3);

    // Despite inserting 32 KiB near the start + patching near the end, >75% of chunks must match!
    let ratio = downloaded_bytes as f64 / v2_bytes.len() as f64;
    assert!(
        ratio < 0.35,
        "expected FastCDC delta savings, downloaded {:.1}% ({downloaded_bytes} / {})",
        ratio * 100.0,
        v2_bytes.len()
    );
}

#[test]
fn discover_mods_handles_flat_and_nested_containers() {
    let home = tempfile::tempdir().unwrap();
    let repo_dir = home.path().join("Main");
    put(repo_dir.join("@Main_Mods/Addons/a.pbo"), b"a");
    put(repo_dir.join("Main_Optional/@HMD/addons/h.pbo"), b"h");
    put(repo_dir.join("Main_Optional/@DUI/addons/d.pbo"), b"d");
    put(repo_dir.join(".stepoff-repo/repo.json"), b"{}");

    let mods = repo::discover_mods(&repo_dir);
    assert_eq!(
        mods,
        vec!["@Main_Mods", "Main_Optional/@DUI", "Main_Optional/@HMD",]
    );
}

#[test]
fn publish_warns_when_server_only_mod_is_inside_public_repo() {
    let home = tempfile::tempdir().unwrap();
    let mut config = setup_repo(home.path());
    config.paths.repo_key.clear();
    let main_dir = config.paths.repos.join("Main");
    put(main_dir.join("@Main_Mods/Addons/a.pbo"), b"client-mod");
    put(main_dir.join("@aliveserver/addons/db.pbo"), b"credentials");

    let cancel = AtomicBool::new(false);
    let published = repo::publish(&config, "Main", "check leak", &cancel, &|_| ()).unwrap();
    assert!(
        published
            .warnings
            .iter()
            .any(|w| w.contains("@aliveserver")),
        "expected leak warning, got: {:?}",
        published.warnings
    );
}

#[test]
fn preview_diff_and_strip_auth_on_publish() {
    let home = tempfile::tempdir().unwrap();
    let mut config = setup_repo(home.path());
    config.paths.repo_key.clear();
    let main_dir = config.paths.repos.join("Main");
    put(main_dir.join("@Main_Mods/Addons/a.pbo"), b"v1");
    put(main_dir.join("@Main_Mods/Addons/b.pbo"), b"keep");

    let rc = config.repo_config_mut("Main");
    rc.base_url = "https://mods.example.org/Main".into();
    rc.strip_auth_on_publish = true;
    rc.auth = Some(RepoAuth {
        kind: "basic".into(),
        username: "admin".into(),
        password: "private-password".into(),
        token: String::new(),
    });

    let cancel = AtomicBool::new(false);
    repo::publish(&config, "Main", "initial", &cancel, &|_| ()).unwrap();

    // Hosted autoconfig.json must strip auth, while standalone .sorepo keeps it for private sharing.
    let hosted: AutoConfig =
        serde_json::from_slice(&fs::read(main_dir.join(META_DIR).join(AUTOCONFIG_FILE)).unwrap())
            .unwrap();
    assert!(hosted.auth.is_none());
    let sorepo_path = home.path().join("private.sorepo");
    repo::export_sorepo(&config, "Main", &sorepo_path).unwrap();
    let private: AutoConfig = serde_json::from_slice(&fs::read(&sorepo_path).unwrap()).unwrap();
    assert_eq!(private.auth.as_ref().unwrap().password, "private-password");

    // Mutate repo and check fast dry-run diff preview.
    put(main_dir.join("@Main_Mods/Addons/a.pbo"), b"v2-changed");
    put(main_dir.join("@NewMod/Addons/c.pbo"), b"new");
    let diff = repo::preview_diff(&config, "Main").unwrap();
    assert_eq!(diff.next_revision, 2);
    assert_eq!(diff.added_mods, ["@NewMod"]);
    assert_eq!(diff.updated_mods, ["@Main_Mods"]);
    assert_eq!(diff.added_files, 1);
    assert_eq!(diff.updated_files, 1);
    assert_eq!(diff.unchanged_files, 1);
    assert!(diff.has_changes());
}
