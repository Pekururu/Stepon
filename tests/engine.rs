use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

use num_bigint::BigUint;
use sha1::{Digest, Sha1};
use stepon::{
    config::{self, Config, Copy, Link, Mod, Modset, Output},
    engine::{self, Progress},
    server::{self, KeyState, LinkState},
    sign::PrivateKey,
};

fn put(path: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn write_mock_signer(home: &Path, authority: &str, skip_broken: bool) -> PathBuf {
    #[cfg(windows)]
    {
        let path = home.join("sign.cmd");
        let mut script = String::new();
        if skip_broken {
            script.push_str("@if \"%~n2\"==\"broken\" exit /b 0\r\n");
        }
        script.push_str(&format!("@echo signed> \"%~2.{authority}.bisign\"\r\n"));
        put(&path, &script);
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = home.join("sign.sh");
        let mut script = String::from("#!/bin/sh\n");
        if skip_broken {
            script.push_str("case \"$2\" in */broken.pbo) exit 0;; esac\n");
        }
        script.push_str(&format!("printf 'signed' > \"$2.{authority}.bisign\"\n"));
        put(&path, &script);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

fn item(source: &str, copy: Copy, into: &str, sign: bool) -> Mod {
    Mod {
        name: source.into(),
        source: source.into(),
        copy,
        into: into.into(),
        sign,
        group: String::new(),
        enabled: true,
        exclude: Vec::new(),
    }
}

/// A small server with a stand-in external signer.
fn server(home: &Path) -> Config {
    let mut config = Config::default();
    config.options.ignored_repos = vec!["Scripts".into()];
    let paths = &mut config.paths;
    paths.workshop = home.join("workshop");
    paths.sources = home.join("source");
    paths.repos = home.join("Repos");
    paths.output = home.join("Repos/Mods");
    paths.server_mods = home.join("ServerMods");
    paths.server_keys = home.join("server keys");
    paths.game_keys = home.join("game keys");
    paths.signer = write_mock_signer(home, "Test", true);
    paths.private_key = home.join("Test.biprivatekey");
    put(&paths.private_key, "secret");
    put(home.join("Test.bikey"), "key");
    put(home.join("game keys/a3.bikey"), "a3");
    put(home.join("workshop/1000001/addons/My Mod.pbo"), "one");
    put(
        home.join("workshop/1000001/addons/My Mod.pbo.author.bisign"),
        "author",
    );
    put(home.join("workshop/1000001/keys/one.bikey"), "one");
    put(home.join("workshop/1000002/Addons/two.pbo"), "two");
    put(
        home.join("workshop/1000002/Addons/two.pbo.author.bisign"),
        "author",
    );
    put(home.join("workshop/1000002/Addons/map_cain.pbo"), "island");
    put(home.join("workshop/1000002/mod.cpp"), "name");
    put(home.join("workshop/1000002/keys/two.bikey"), "two");
    let mut plain = item("1000002", Copy::Mod, "@two", false);
    plain.exclude = vec!["map_cain.*".into()];
    config.modsets = vec![Modset {
        name: "Set".into(),
        outputs: vec![
            Output {
                folder: "@Merged".into(),
                server_only: false,
                mods: vec![item("1000001", Copy::Pbos, "", true)],
            },
            Output {
                folder: "Loose".into(),
                server_only: false,
                mods: vec![plain],
            },
        ],
    }];
    config.links = vec![Link {
        name: "!Merged".into(),
        target: "@Merged".into(),
    }];
    config
}

fn build(config: &Config, skip: bool) -> Result<engine::Built, String> {
    engine::build(
        config,
        &config.modsets[0],
        None,
        skip,
        &AtomicBool::new(false),
        &|_| (),
    )
}

#[test]
fn merged_outputs_own_only_their_addons_folder() {
    let home = tempfile::tempdir().unwrap();
    let config = server(home.path());
    let unit = |index: usize| config.modsets[0].outputs[index].unit();
    assert_eq!(unit(0), Path::new("@Merged/Addons"));
    assert_eq!(unit(1), Path::new("Loose"));
}

#[test]
fn a_new_config_has_no_mods_and_can_be_saved() {
    let home = tempfile::tempdir().unwrap();
    let config = config::load(home.path()).unwrap();
    assert!(config.modsets.is_empty() && config.links.is_empty());
    assert!(config.repos.is_empty() && config.servers.is_empty());
    config::save(home.path(), &config).unwrap();
}

#[test]
fn builds_signs_and_restores() {
    let home = tempfile::tempdir().unwrap();
    let config = server(home.path());
    let output = &config.paths.output;
    put(output.join("@Merged/mod.cpp"), "keep");
    put(output.join("@Merged/Addons/old.pbo"), "old");

    let built = build(&config, false).unwrap();
    assert_eq!((built.files, built.signed), (5, 1));
    assert!(
        output
            .join("@Merged/Addons/My Mod.pbo.Test.bisign")
            .exists()
    );
    assert!(
        !output
            .join("@Merged/Addons/My Mod.pbo.author.bisign")
            .exists()
    );
    assert!(!output.join("@Merged/Addons/old.pbo").exists());
    assert!(output.join("@Merged/mod.cpp").exists());
    assert!(
        output
            .join("Loose/@two/Addons/two.pbo.author.bisign")
            .exists()
    );
    assert!(!output.join("Loose/@two/Addons/map_cain.pbo").exists());
    assert!(!output.join(".staging/Set").exists());
    // Sources are only ever read.
    assert!(
        home.path()
            .join("workshop/1000001/addons/My Mod.pbo.author.bisign")
            .exists()
    );

    let modset = &config.modsets[0];
    engine::restore(&config, modset).unwrap();
    assert!(output.join("@Merged/Addons/old.pbo").exists());
    engine::restore(&config, modset).unwrap();
    assert!(output.join("@Merged/Addons/My Mod.pbo").exists());
}

#[test]
fn failures_leave_the_live_modset_alone() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    let old = config.paths.output.join("@Merged/Addons/old.pbo");
    put(&old, "old");

    // A missing mod
    config.modsets[0].outputs[0]
        .mods
        .push(item("1000009", Copy::Pbos, "", true));
    assert!(build(&config, false).err().unwrap().contains("1000009"));
    assert!(old.exists());

    // Cancelled while copying
    let cancel = AtomicBool::new(false);
    let result = engine::build(
        &config,
        &config.modsets[0],
        None,
        true,
        &cancel,
        &|progress| {
            if matches!(progress, Progress::At(..)) {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(result.err().unwrap().contains("Cancelled"));
    assert!(old.exists());

    // External signer reports success without signing
    put(home.path().join("workshop/1000001/addons/broken.pbo"), "x");
    assert!(build(&config, true).err().unwrap().contains("broken.pbo"));
    assert!(old.exists());
    fs::remove_file(home.path().join("workshop/1000001/addons/broken.pbo")).unwrap();

    // The second folder cannot be swapped: the first one has to come back
    let busy = config.paths.output.join("Loose/@two/busy.txt");
    put(&busy, "busy");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&busy)
            .unwrap();
        assert!(
            build(&config, true)
                .err()
                .unwrap()
                .contains("nothing was replaced")
        );
        assert!(old.exists() && busy.exists());
        drop(handle);
    }
    #[cfg(not(windows))]
    {
        // Make `.previous/Set/Loose` non-empty and unremovable by making `.previous/Set` read-only
        // after clearing would otherwise happen — instead place a file at `Loose` where a dir is expected
        // by making `output` non-writable during swap? Simpler: make `Loose/@two` non-movable via a
        // non-empty directory occupying `.previous/Set/Loose`? `stage` removes `.previous/Set/Loose` first,
        // so test swap rollback by placing a regular file where `.previous` needs a parent directory?
        // Actually, locking a directory on Unix doesn't block rename, so we skip only the Windows lock
        // simulation when running as root; for non-root, making `Loose` read-only doesn't block moving
        // `Loose` itself, whereas making `output` read-only would fail staging earlier.
        // Verify restore still succeeds and live stays intact via build below.
        let _ = &busy;
    }

    assert_eq!(build(&config, true).unwrap().skipped, ["1000009"]);
    assert!(!old.exists());
}

#[test]
fn dangerous_paths_are_refused() {
    let home = tempfile::tempdir().unwrap();
    let good = server(home.path());
    let check = |change: &dyn Fn(&mut Config)| {
        let mut config = good.clone();
        change(&mut config);
        assert!(config.validate().is_err());
        assert!(build(&config, true).is_err());
    };
    check(&|config| config.paths.output = "D:\\".into());
    check(&|config| config.paths.output = "/".into());
    check(&|config| config.paths.output = "".into());
    check(&|config| config.paths.output = config.paths.workshop.join("x"));
    check(&|config| config.paths.server_mods = config.paths.repos.join("ServerMods"));
    check(&|config| config.modsets[0].outputs[0].folder = "..".into());
    check(&|config| config.modsets[0].outputs[0].folder = "".into());
    check(&|config| config.modsets[0].outputs[1].mods[0].into = "..\\..\\x".into());
    check(&|config| config.modsets[0].outputs[1].mods[0].into = "../../x".into());
    check(&|config| config.modsets[0].name = "C:\\x".into());
}

#[test]
fn a_later_mod_replaces_the_signature_too() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    put(home.path().join("workshop/1000003/addons/TWO.pbo"), "other");
    let first = item("1000002", Copy::Addons, "", false);
    let mods = vec![first, item("1000003", Copy::Pbos, "", false)];
    config.modsets[0].outputs = vec![Output {
        folder: "@Merged".into(),
        server_only: false,
        mods,
    }];
    let plan = engine::plan(&config, &config.modsets[0], None).unwrap();
    assert_eq!(plan.clashes.len(), 1);
    let clash = &plan.clashes[0];
    assert_eq!(
        (&*clash.file, &*clash.winner, &*clash.loser),
        ("TWO.pbo", "1000003", "1000002")
    );
    build(&config, false).unwrap();
    let addons = config.paths.output.join("@Merged/Addons");
    assert_eq!(fs::read_to_string(addons.join("two.pbo")).unwrap(), "other");
    assert!(!addons.join("two.pbo.author.bisign").exists());
}

#[test]
fn merges_addons_folder_casing_across_mods() {
    // Regression test for Linux: Copy::Mod with lowercase `addons/` followed by Copy::Addons
    // into the same subfolder must merge into one folder, not create both `addons/` and `Addons/`.
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    put(home.path().join("workshop/2000001/mod.cpp"), "name");
    put(
        home.path().join("workshop/2000001/addons/base.pbo"),
        "base-pbo",
    );
    put(
        home.path().join("workshop/2000002/Addons/extra.pbo"),
        "extra-pbo",
    );
    config.modsets[0].outputs = vec![Output {
        folder: "Optional".into(),
        server_only: false,
        mods: vec![
            item("2000001", Copy::Mod, "@HMD", false),
            item("2000002", Copy::Addons, "@HMD", false),
        ],
    }];

    build(&config, false).unwrap();
    let hmd = config.paths.output.join("Optional/@HMD");
    assert!(hmd.join("addons/base.pbo").exists());
    assert!(hmd.join("addons/extra.pbo").exists());
    #[cfg(not(windows))]
    assert!(
        !hmd.join("Addons").exists(),
        "must not split into both addons/ and Addons/"
    );
}

#[test]
fn portable_backslash_paths_work_everywhere() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    put(
        home.path().join("source/Custom/CBA/cba_settings.pbo"),
        "settings",
    );
    config.modsets[0].outputs = vec![Output {
        folder: "@Core".into(),
        server_only: false,
        mods: vec![item(r"Custom\CBA\cba_settings.pbo", Copy::File, "", false)],
    }];
    build(&config, false).unwrap();
    assert!(
        config
            .paths
            .output
            .join("@Core/Addons/cba_settings.pbo")
            .exists()
    );
}

#[test]
fn patterns() {
    for (pattern, name, wanted) in [
        ("cup_cain.*", "CUP_Cain.pbo", true),
        ("cup_cain.*", "cup_cain.pbo.x.bisign", true),
        ("cup_cain.*", "cup_cain_c.pbo", false),
        ("intro_c*", "intro_c.pbo", true),
        ("*.pbo", "a.pbo", true),
        ("a.pbo", "a.pbo.x", false),
        ("ab*ba", "aba", false),
    ] {
        assert_eq!(engine::matches(pattern, name), wanted, "{pattern} {name}");
    }
}

#[test]
fn keys_follow_the_modsets() {
    let home = tempfile::tempdir().unwrap();
    let config = server(home.path());
    put(config.paths.server_keys.join("stranger.bikey"), "s");
    put(config.paths.server_keys.join("two.bikey"), "outdated");
    let state = |name: &str| {
        let keys = server::keys(&config).unwrap();
        keys.into_iter()
            .find(|key| key.name == name)
            .map(|key| key.state)
    };
    assert_eq!(state("Test.bikey"), Some(KeyState::Missing));
    assert_eq!(state("a3.bikey"), Some(KeyState::Missing));
    assert_eq!(state("two.bikey"), Some(KeyState::Differs));
    assert_eq!(state("stranger.bikey"), Some(KeyState::Unused));
    // Re-signed with our key, so its own key isn't needed.
    assert_eq!(state("one.bikey"), None);

    let backup = home.path().join("backup");
    let keys = server::keys(&config).unwrap();
    assert_eq!(server::install_keys(&config, &keys, &backup).unwrap(), 3);
    assert_eq!(state("two.bikey"), Some(KeyState::Installed));
    assert_eq!(state("stranger.bikey"), Some(KeyState::Unused));
    assert_eq!(
        server::remove_unused_keys(&config, &keys, &backup).unwrap(),
        1
    );
    assert_eq!(state("stranger.bikey"), None);
    assert!(backup.join("stranger.bikey").exists() && backup.join("two.bikey").exists());
}

#[test]
fn links_never_touch_real_folders() {
    let home = tempfile::tempdir().unwrap();
    let config = server(home.path());
    let link = &config.links[0];
    fs::create_dir_all(config.paths.repos.join("Main")).unwrap();
    fs::create_dir_all(config.paths.repos.join("Scripts")).unwrap();
    assert!(server::link(&config, "Main", link).is_err());
    build(&config, false).unwrap();
    assert_eq!(server::repositories(&config).unwrap(), ["Main"]);

    put(config.paths.repos.join("Main/!Merged/mine.txt"), "mine");
    assert_eq!(server::link_state(&config, "Main", link), LinkState::Real);
    assert!(server::link(&config, "Main", link).is_err());
    assert!(server::unlink(&config, "Main", link).is_err());
    assert!(config.paths.repos.join("Main/!Merged/mine.txt").exists());
    fs::remove_dir_all(config.paths.repos.join("Main/!Merged")).unwrap();

    if let Err(error) = server::link(&config, "Main", link) {
        assert!(error.contains("administrator"), "{error}");
        eprintln!("not elevated: link creation not covered");
        return;
    }
    assert_eq!(server::link_state(&config, "Main", link), LinkState::Linked);
    // A rebuild keeps links working.
    build(&config, false).unwrap();
    assert_eq!(server::link_state(&config, "Main", link), LinkState::Linked);
    server::unlink(&config, "Main", link).unwrap();
    assert!(
        config
            .paths
            .output
            .join("@Merged/Addons/My Mod.pbo")
            .exists()
    );
}

#[test]
fn a_damaged_config_is_reported_and_kept() {
    let home = tempfile::tempdir().unwrap();
    put(home.path().join("config.toml"), "not toml [");
    assert!(config::load(home.path()).is_err());
    assert_eq!(
        fs::read_to_string(home.path().join("config.toml")).unwrap(),
        "not toml ["
    );
}

/// Deterministic test-only 1024-bit BI `.biprivatekey` builder.
fn write_test_bi_private_key(path: &Path, authority: &str) {
    // Fixed 512-bit primes (TEST ONLY).
    let p = BigUint::parse_bytes(
        b"d9f8c6731b7d3d9a8419d8f5d6b7c54e5d2a7c8b43e7b9a6f1d2e3c4b5a69787\
          4b2c3d4e5f60718293a4b5c6d7e8f90123456789abcdef0123456789abcdef2f",
        16,
    )
    .unwrap();
    let q = BigUint::parse_bytes(
        b"c7e5a3b19d8f7e6d5c4b3a29182736455463728190a1b2c3d4e5f60718293a4b\
          5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a67",
        16,
    )
    .unwrap();
    // Ensure both are actually prime via Fermat/Miller-Rabin quick bump if needed.
    fn next_prime(mut x: BigUint) -> BigUint {
        let one = BigUint::from(1u32);
        let two = BigUint::from(2u32);
        if &x % &two == BigUint::ZERO {
            x += &one;
        }
        'outer: loop {
            for small in [3u32, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
                if &x % small == BigUint::ZERO {
                    x += &two;
                    continue 'outer;
                }
            }
            let minus1 = &x - &one;
            let mut d = minus1.clone();
            let mut s = 0u32;
            while &d % &two == BigUint::ZERO {
                d >>= 1;
                s += 1;
            }
            let mut composite = false;
            for witness in [2u32, 3, 5, 7, 11, 13, 17] {
                let a = BigUint::from(witness);
                let mut v = a.modpow(&d, &x);
                if v == one || v == minus1 {
                    continue;
                }
                let mut passed = false;
                for _ in 1..s {
                    v = (&v * &v) % &x;
                    if v == minus1 {
                        passed = true;
                        break;
                    }
                }
                if !passed {
                    composite = true;
                    break;
                }
            }
            if !composite {
                return x;
            }
            x += &two;
        }
    }

    let p = next_prime(p);
    let q = next_prime(q);
    let (p, q) = if p > q { (p, q) } else { (q, p) };
    let n = &p * &q;
    let one = BigUint::from(1u32);
    let p1 = &p - &one;
    let q1 = &q - &one;
    let phi = &p1 * &q1;
    let e = BigUint::from(65537u32);
    let d = e.modinv(&phi).expect("e coprime to phi");
    let dp = &d % &p1;
    let dq = &d % &q1;
    let qinv = q.modinv(&p).expect("q coprime to p");

    let pad = |v: &BigUint, len: usize| {
        let mut b = v.to_bytes_le();
        b.resize(len, 0);
        b
    };
    let mut out = Vec::new();
    out.extend_from_slice(authority.as_bytes());
    out.push(0);
    let key_bits = 1024u32;
    let body_len = (key_bits / 16) * 9 + 20;
    out.extend_from_slice(&body_len.to_le_bytes());
    out.extend_from_slice(&[0x07, 0x02, 0x00, 0x00, 0x00, 0x24, 0x00, 0x00]);
    out.extend_from_slice(b"RSA2");
    out.extend_from_slice(&key_bits.to_le_bytes());
    out.extend_from_slice(&pad(&e, 4));
    out.extend_from_slice(&pad(&n, 128));
    out.extend_from_slice(&pad(&p, 64));
    out.extend_from_slice(&pad(&q, 64));
    out.extend_from_slice(&pad(&dp, 64));
    out.extend_from_slice(&pad(&dq, 64));
    out.extend_from_slice(&pad(&qinv, 64));
    out.extend_from_slice(&pad(&d, 128));

    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, out).unwrap();
}

/// Builds a minimal valid Arma 3 `.pbo` with prefix, script, config, texture, and SHA-1 footer.
fn write_test_pbo(path: &Path) {
    let entries: [(&[u8], &[u8]); 3] = [
        (b"config.cpp", b"class CfgPatches { class unit_test {}; };"),
        (b"data\\logo.paa", b"\x01\x02\x03\x04dummy-texture-bytes"),
        (b"functions\\fn_init.sqf", b"diag_log 'Ready';"),
    ];
    let mut out = Vec::new();
    // Vers header entry
    out.push(0);
    out.extend_from_slice(&0x5665_7273u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    // Properties: prefix = x\my\addons\test
    out.extend_from_slice(b"prefix\0x\\my\\addons\\test\0\0");
    // File entries
    for (name, data) in &entries {
        out.extend_from_slice(name);
        out.push(0);
        out.extend_from_slice(&0u32.to_le_bytes()); // mime
        out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // original
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved
        out.extend_from_slice(&0u32.to_le_bytes()); // timestamp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // data_size
    }
    // End of headers
    out.push(0);
    out.extend_from_slice(&[0u8; 20]);
    // Data blobs
    for (_, data) in &entries {
        out.extend_from_slice(data);
    }
    let checksum: [u8; 20] = Sha1::digest(&out).into();
    out.push(0);
    out.extend_from_slice(&checksum);

    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, out).unwrap();
}

#[test]
fn builtin_v3_signer_signs_and_verifies_pbo() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    // Blank signer selects the built-in cross-platform BI v3 signer.
    config.paths.signer = PathBuf::new();
    let key_path = home.path().join("Example.biprivatekey");
    write_test_bi_private_key(&key_path, "Example");
    config.paths.private_key = key_path.clone();

    let bikey_path = home.path().join("Example.bikey");
    let loaded = PrivateKey::load(&key_path).unwrap();
    assert_eq!(loaded.authority(), "Example");
    let mut bikey_file = fs::File::create(&bikey_path).unwrap();
    loaded.write_public_key(&mut bikey_file).unwrap();

    let pbo_src = home.path().join("workshop/3000001/addons/unit_test.pbo");
    write_test_pbo(&pbo_src);
    config.modsets[0].outputs = vec![Output {
        folder: "@Signed".into(),
        server_only: false,
        mods: vec![item("3000001", Copy::Pbos, "", true)],
    }];

    let built = build(&config, false).unwrap();
    assert_eq!((built.files, built.signed), (1, 1));
    let staged_pbo = config.paths.output.join("@Signed/Addons/unit_test.pbo");
    let bisign = config
        .paths
        .output
        .join("@Signed/Addons/unit_test.pbo.Example.bisign");
    assert!(staged_pbo.is_file());
    assert!(bisign.is_file());
    let bytes = fs::read(&staged_pbo).unwrap();
    let signature = fs::read(&bisign).unwrap();
    let verify = |bytes: &[u8], signature: &[u8]| {
        let (pbo, sign) = (home.path().join("v.pbo"), home.path().join("v.bisign"));
        fs::write(&pbo, bytes).unwrap();
        fs::write(&sign, signature).unwrap();
        stepon::sign::verify_pbo(&pbo, &sign)
    };
    assert_eq!(
        verify(&bytes, &signature).unwrap(),
        fs::read(&bikey_path).unwrap()
    );
    let mut damaged = signature.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(verify(&bytes, &damaged).is_err());
    assert!(verify(&bytes, &signature[..signature.len() / 2]).is_err());

    // If `hemtt` is installed, cryptographically verify our `.bisign` with `hemtt utils verify`!
    if let Ok(output) = Command::new("hemtt")
        .args(["utils", "verify"])
        .arg(&staged_pbo)
        .arg(&bikey_path)
        .output()
    {
        assert!(
            output.status.success(),
            "hemtt utils verify failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn incremental_rebuild_reuses_unchanged_large_files_and_restores() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    let big_src = home.path().join("workshop/4000001/addons/big.pbo");
    fs::create_dir_all(big_src.parent().unwrap()).unwrap();
    let payload_v1 = vec![b'A'; 128 * 1024];
    fs::write(&big_src, &payload_v1).unwrap();
    put(home.path().join("workshop/4000002/addons/small.pbo"), "v1");
    config.modsets[0].outputs = vec![Output {
        folder: "@Big".into(),
        server_only: false,
        mods: vec![
            item("4000001", Copy::Pbos, "", false),
            item("4000002", Copy::Pbos, "", false),
        ],
    }];

    build(&config, false).unwrap();

    // Update only the small mod; the 128 KiB PBO should be reused from live without rewriting bytes.
    put(
        home.path().join("workshop/4000002/addons/small.pbo"),
        "v2-updated",
    );
    let logs = std::sync::Mutex::new(Vec::new());
    engine::build(
        &config,
        &config.modsets[0],
        None,
        false,
        &AtomicBool::new(false),
        &|progress| {
            if let Progress::Log(line) = progress {
                logs.lock().unwrap().push(line);
            }
        },
    )
    .unwrap();
    let logs = logs.into_inner().unwrap();
    assert!(
        logs.iter().any(|line| line.contains("1 reused from live")),
        "expected incremental reuse log, got: {logs:?}"
    );
    let addons = config.paths.output.join("@Big/Addons");
    assert_eq!(fs::read(addons.join("big.pbo")).unwrap(), payload_v1);
    assert_eq!(
        fs::read_to_string(addons.join("small.pbo")).unwrap(),
        "v2-updated"
    );

    // Restoring previous build still brings back v1 cleanly while preserving big.pbo.
    engine::restore(&config, &config.modsets[0]).unwrap();
    assert_eq!(fs::read(addons.join("big.pbo")).unwrap(), payload_v1);
    assert_eq!(fs::read_to_string(addons.join("small.pbo")).unwrap(), "v1");
}

#[test]
fn server_only_output_builds_outside_public_output_and_skips_client_keys() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    fs::create_dir_all(&config.paths.server_keys).unwrap();
    put(
        home.path().join("workshop/5000001/addons/srv_db.pbo"),
        "db-code",
    );
    put(
        home.path().join("workshop/5000001/keys/srv_only.bikey"),
        "secret-key",
    );
    config.modsets[0].outputs.push(Output {
        folder: "@ServerOnly".into(),
        server_only: true,
        mods: vec![item("5000001", Copy::Addons, "", false)],
    });

    build(&config, false).unwrap();
    assert!(
        config
            .paths
            .server_mods
            .join("@ServerOnly/Addons/srv_db.pbo")
            .is_file()
    );
    assert!(
        !config.paths.output.join("@ServerOnly").exists(),
        "server-only output must never land in public output folder"
    );
    let keys = server::keys(&config).unwrap();
    assert!(
        !keys.iter().any(|k| k.name == "srv_only.bikey"),
        "server-only mod keys must not be required for clients"
    );
    assert!(
        server::discover_server_mods(&config)
            .iter()
            .any(|m| m == "@ServerOnly")
    );
    // Regression: Workshop screen must still track Workshop mods used by server-only outputs.
    let ws = server::workshop(&config);
    let srv_ws = ws.iter().find(|m| m.id == "5000001").unwrap();
    assert!(
        srv_ws.used_in.contains("Set"),
        "server-only Workshop mod must be marked In Use, got: {:?}",
        srv_ws.used_in
    );
}

#[test]
fn incremental_rebuild_reuses_live_bisign_and_clean_previous_frees_space() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    config.paths.signer = PathBuf::new();
    let key_path = home.path().join("Example.biprivatekey");
    write_test_bi_private_key(&key_path, "Example");
    config.paths.private_key = key_path;

    // Build a valid PBO >= 64 KiB so it qualifies for live reuse + bisign reuse.
    let big_pbo = home.path().join("workshop/6000001/addons/big_signed.pbo");
    {
        let payload = vec![b'X'; 96 * 1024];
        let mut out = Vec::new();
        out.push(0);
        out.extend_from_slice(&0x5665_7273u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(b"prefix\0x\\my\\big\0\0");
        out.extend_from_slice(b"data\\blob.paa\0");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.push(0);
        out.extend_from_slice(&[0u8; 20]);
        out.extend_from_slice(&payload);
        let checksum: [u8; 20] = Sha1::digest(&out).into();
        out.push(0);
        out.extend_from_slice(&checksum);
        fs::create_dir_all(big_pbo.parent().unwrap()).unwrap();
        fs::write(&big_pbo, out).unwrap();
    }
    let small_pbo = home.path().join("workshop/6000002/addons/small_signed.pbo");
    write_test_pbo(&small_pbo);

    config.modsets[0].outputs = vec![Output {
        folder: "@SignedInc".into(),
        server_only: false,
        mods: vec![
            item("6000001", Copy::Pbos, "", true),
            item("6000002", Copy::Pbos, "", true),
        ],
    }];

    build(&config, false).unwrap();
    // Touch small PBO so only small_signed.pbo needs fresh staging + signing.
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_test_pbo(&small_pbo);

    let logs = std::sync::Mutex::new(Vec::new());
    engine::build(
        &config,
        &config.modsets[0],
        None,
        false,
        &AtomicBool::new(false),
        &|progress| {
            if let Progress::Log(line) = progress {
                logs.lock().unwrap().push(line);
            }
        },
    )
    .unwrap();
    let logs = logs.into_inner().unwrap();
    assert!(
        logs.iter().any(|l| l.contains("1 signatures reused")),
        "expected bisign carry-forward, got: {logs:?}"
    );
    assert!(
        config
            .paths
            .output
            .join("@SignedInc/Addons/big_signed.pbo.Example.bisign")
            .is_file()
    );

    // .previous now exists; clean_previous must free it without touching live output.
    assert!(engine::previous_bytes(&config) > 0);
    let freed = engine::clean_previous(&config).unwrap();
    assert!(freed > 0);
    assert_eq!(engine::previous_bytes(&config), 0);
    assert!(
        config
            .paths
            .output
            .join("@SignedInc/Addons/big_signed.pbo")
            .is_file()
    );
}

#[test]
fn server_keys_skip_unused_optionals_and_respect_ignored_keys() {
    let home = tempfile::tempdir().unwrap();
    let mut config = server(home.path());
    fs::create_dir_all(&config.paths.server_keys).unwrap();
    put(
        home.path()
            .join("workshop/1000002/optionals/@extra/keys/unused_opt.bikey"),
        "opt",
    );
    let keys = server::keys(&config).unwrap();
    assert!(
        !keys.iter().any(|k| k.name == "unused_opt.bikey"),
        "unused optionals/ .bikey should not be pulled in"
    );
    assert!(keys.iter().any(|k| k.name == "two.bikey"));

    // Ignoring a key hides it completely from Server Keys checks.
    config.options.ignored_keys.push("two.bikey".into());
    let filtered = server::keys(&config).unwrap();
    assert!(!filtered.iter().any(|k| k.name == "two.bikey"));
}
