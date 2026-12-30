//! First-run discovery, server configuration and preflight checks shared by the GUI.
use crate::{
    arma_server::{self, LaunchPlan},
    config::{Config, ServerProfile},
};
use std::{
    env, fs,
    io::Write,
    net::UdpSocket,
    path::{Path, PathBuf},
};

pub fn server_binary() -> &'static str {
    if cfg!(windows) {
        "arma3server_x64.exe"
    } else {
        "arma3server_x64"
    }
}
pub fn steam_binary() -> &'static str {
    if cfg!(windows) {
        "steamcmd.exe"
    } else {
        "steamcmd.sh"
    }
}
pub fn locate(path: &Path) -> Option<PathBuf> {
    if path.components().count() == 1 {
        return env::split_paths(&env::var_os("PATH")?)
            .map(|dir| dir.join(path))
            .find(|p| p.is_file());
    }
    path.is_file().then(|| path.to_owned())
}

pub fn clean(root: &Path) -> Config {
    let mut c = Config::default();
    let p = &mut c.paths;
    p.sources = root.join("Sources");
    p.output = root.join("Builds");
    p.repos = root.join("Repositories");
    p.server_mods = root.join("ServerMods");
    p.server_exe = root.join("Server").join(server_binary());
    p.server_keys = root.join("Server/keys");
    p.workshop = root.join("steamapps/workshop/content/107410");
    p.game_keys = root.join("steamapps/common/Arma 3/Keys");
    p.steamcmd = root.join("SteamCMD").join(steam_binary());
    c
}

pub fn discover(root: &Path) -> Config {
    let mut c = clean(root);
    let p = &mut c.paths;
    let mut libraries = vec![root.to_owned()];
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        libraries.extend(
            [
                ".local/share/Steam",
                ".steam/steam",
                "Library/Application Support/Steam",
                "Steam",
            ]
            .map(|s| home.join(s)),
        );
    }
    for env in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(dir) = env::var_os(env) {
            libraries.push(PathBuf::from(dir).join("Steam"));
        }
    }
    if cfg!(windows) {
        libraries.extend(["C:/Steam", "D:/Steam", "G:/Steam"].map(PathBuf::from));
    }
    for path in libraries.clone() {
        if let Ok(vdf) = fs::read_to_string(path.join("steamapps/libraryfolders.vdf")) {
            for line in vdf.lines() {
                let fields: Vec<_> = line.split('"').collect();
                if fields.get(1) == Some(&"path")
                    && let Some(s) = fields.get(3)
                {
                    libraries.push(PathBuf::from(s.replace("\\\\", "\\")));
                }
            }
        }
    }
    for lib in libraries {
        let apps = lib.join("steamapps");
        let exe = apps.join("common/Arma 3 Server").join(server_binary());
        if !p.server_exe.is_file() && exe.is_file() {
            p.server_exe = exe;
        }
        let mods = apps.join("workshop/content/107410");
        if !p.workshop.is_dir() && mods.is_dir() {
            p.workshop = mods;
        }
        let keys = apps.join("common/Arma 3/Keys");
        if !p.game_keys.is_dir() && keys.is_dir() {
            p.game_keys = keys;
        }
        for exe in [
            lib.join(steam_binary()),
            lib.join("steamcmd").join(steam_binary()),
        ] {
            if !p.steamcmd.is_file() && exe.is_file() {
                p.steamcmd = exe;
            }
        }
    }
    if !p.steamcmd.is_file()
        && let Some(cmd) = locate(Path::new(if cfg!(windows) {
            "steamcmd.exe"
        } else {
            "steamcmd"
        }))
    {
        p.steamcmd = cmd;
    }
    p.server_keys = p.server_exe.with_file_name("keys");
    c
}

pub fn storage(root: &Path) -> Result<u64, String> {
    if !root.is_absolute() || root.parent().is_none() {
        return Err("Choose an absolute workspace folder below the drive root".into());
    }
    fs::create_dir_all(root).map_err(|e| format!("Cannot create {}: {e}", root.display()))?;
    let probe = root.join(format!(".stepon-write-test-{}", std::process::id()));
    fs::File::create_new(&probe)
        .and_then(|_| fs::remove_file(probe))
        .map_err(|e| format!("Cannot write to {}: {e}", root.display()))?;
    fs2::available_space(root).map_err(|e| e.to_string())
}
pub fn workshop_number(value: &str) -> Option<&str> {
    let s = value.trim();
    let id = if s.starts_with("https://steamcommunity.com/")
        || s.starts_with("http://steamcommunity.com/")
    {
        s.split_once('?')?
            .1
            .split('&')
            .find_map(|p| p.strip_prefix("id="))?
    } else {
        s
    };
    crate::config::workshop_id(id).filter(|v| *v == id && id.parse::<u64>().is_ok())
}

pub fn mission_dir(exe: &Path) -> PathBuf {
    let dir = exe.with_file_name("mpmissions");
    if dir.is_dir() {
        dir
    } else {
        exe.with_file_name("MPMissions")
    }
}
pub fn missions(exe: &Path) -> Vec<String> {
    let mut list = Vec::new();
    for file in fs::read_dir(mission_dir(exe))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = file.path();
        if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("pbo"))
            && path.is_file()
            && let Some(name) = path.file_stem().and_then(|n| n.to_str())
            && valid_mission(name)
        {
            list.push(name.to_string())
        }
    }
    list.sort();
    list
}
fn valid_mission(name: &str) -> bool {
    name.contains('.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains(['/', '\\', ':', '"', ';'])
        && !name.chars().any(char::is_control)
}
fn exclusive(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
pub fn import_mission(exe: &Path, source: &Path) -> Result<String, String> {
    if !exe.is_absolute() || !exe.is_file() {
        return Err("Locate the server executable first".into());
    }
    let name = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !valid_mission(name)
        || !source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pbo"))
    {
        return Err("Select a mission named MissionName.Map.pbo".into());
    }
    let dir = mission_dir(exe);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(source.file_name().unwrap());
    let mut input = fs::File::open(source).map_err(|e| e.to_string())?;
    let mut output =
        exclusive(&target).map_err(|e| format!("Cannot create {}: {e}", target.display()))?;
    if let Err(e) = std::io::copy(&mut input, &mut output) {
        drop(output);
        let _ = fs::remove_file(target);
        return Err(e.to_string());
    }
    Ok(format!("Installed {name}. Add it to the rotation below."))
}

pub const LEVELS: [&str; 3] = ["Recruit", "Regular", "Veteran"];
#[derive(Clone, Debug, PartialEq)]
pub struct Gameplay {
    pub hostname: String,
    pub max_players: String,
    pub password: String,
    pub admin: String,
    pub level: usize,
    pub rotation: Vec<String>,
}
impl Gameplay {
    pub fn new(name: &str) -> Self {
        Self {
            hostname: name.into(),
            max_players: "32".into(),
            password: String::new(),
            admin: String::new(),
            level: 1,
            rotation: vec![],
        }
    }
    pub fn render(&self) -> Result<String, String> {
        let players = self
            .max_players
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("Enter a positive player limit")?;
        if self.hostname.trim().is_empty() {
            return Err("Enter a server name".into());
        }
        for v in [&self.hostname, &self.password, &self.admin] {
            if v.contains('"') || v.chars().any(char::is_control) {
                return Err("Names and passwords cannot contain quotes or line breaks".into());
            }
        }
        let mut cfg = format!(
            "// Managed by Stepon\nhostname = \"{}\";\nmaxPlayers = {players};\npassword = \"{}\";\npasswordAdmin = \"{}\";\nverifySignatures = 2;\n",
            self.hostname, self.password, self.admin
        );
        let level = LEVELS.get(self.level).ok_or("Choose a difficulty")?;
        cfg.push_str(&format!("forcedDifficulty = \"{level}\";\n"));
        if !self.rotation.is_empty() {
            cfg.push_str("class Missions {\n");
            for (i, name) in self.rotation.iter().enumerate() {
                if !valid_mission(name) {
                    return Err(format!("Invalid mission name: {name}"));
                }
                cfg.push_str(&format!(
                    "    class Mission{i} {{ template = \"{name}\"; difficulty = \"{level}\"; }};\n"
                ));
            }
            cfg.push_str("};\n");
        }
        Ok(cfg)
    }
    /// Only edit files we can round-trip without losing server-specific directives.
    pub fn load(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let mut lines = text.lines();
        if lines.next()? != "// Managed by Stepon" {
            return None;
        }
        let mut field = || Some(lines.next()?.split('"').nth(1)?.to_owned());
        let hostname = field()?;
        let max_players = lines
            .next()?
            .strip_prefix("maxPlayers = ")?
            .strip_suffix(';')?
            .to_string();
        let mut field = || Some(lines.next()?.split('"').nth(1)?.to_owned());
        let password = field()?;
        let admin = field()?;
        if lines.next()? != "verifySignatures = 2;" {
            return None;
        }
        let level = lines.next()?.split('"').nth(1)?;
        let level = LEVELS.iter().position(|l| *l == level)?;
        let rotation = lines
            .filter_map(|s| s.split('"').nth(1).map(String::from))
            .collect();
        let result = Self {
            hostname,
            max_players,
            password,
            admin,
            level,
            rotation,
        };
        (result.render().ok()? == text).then_some(result)
    }
    pub fn create(&self, base: &Path, port: u16) -> Result<PathBuf, String> {
        let text = self.render()?;
        let dir = base.join("servers").join(port.to_string());
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for i in 0..10000 {
            let path = dir.join(if i == 0 {
                "server.cfg".into()
            } else {
                format!("server-{i}.cfg")
            });
            match exclusive(&path) {
                Ok(mut file) => {
                    file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
                    return Ok(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("No free configuration filename".into())
    }
}
pub fn config_path(exe: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() || path.as_os_str().is_empty() {
        path.to_owned()
    } else {
        exe.parent().unwrap_or(Path::new("")).join(path)
    }
}
#[derive(Clone, Default)]
pub struct Readiness {
    pub blockers: Vec<String>,
    pub notes: Vec<String>,
    pub missions: Vec<String>,
    pub gameplay: Option<Gameplay>,
}
pub fn check(
    config: &Config,
    p: &ServerProfile,
    plan: &LaunchPlan,
    check_ports: bool,
) -> Readiness {
    let mut r = Readiness::default();
    let exe = locate(&plan.executable).unwrap_or_else(|| plan.executable.clone());
    if !exe.is_file() {
        r.blockers
            .push("Server executable missing. Locate it or install the server.".into());
    } else {
        #[cfg(unix)]
        if let Ok(meta) = exe.metadata() {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                r.blockers.push("Server file is not executable".into());
            }
        }
        r.missions = missions(&exe);
    }
    for file in [&p.config_file, &p.basic_cfg] {
        let file = config_path(&exe, file);
        if !file.as_os_str().is_empty() && !file.is_file() {
            r.blockers.push(format!("Missing file: {}", file.display()));
        }
    }
    r.gameplay = Gameplay::load(&config_path(&exe, &p.config_file));
    if let Some(game) = &r.gameplay {
        for m in &game.rotation {
            if !r.missions.contains(m) {
                r.blockers.push(format!("Missing mission: {m}.pbo"));
            }
        }
    }
    if p.port == 0
        || p.port
            .checked_add(arma_server::ARMA_PORT_SPAN - 1)
            .is_none()
    {
        r.blockers.push("Enter a game port from 1 to 65530".into());
    } else if check_ports {
        for port in p.port..=p.port + (arma_server::ARMA_PORT_SPAN - 1) {
            if let Err(e) = UdpSocket::bind(("0.0.0.0", port)) {
                r.blockers.push(format!("UDP {port} unavailable: {e}"));
            }
        }
    }
    if !p.event.is_empty()
        && !config
            .repo_config(&p.repository)
            .events
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&p.event))
    {
        r.blockers
            .push(format!("Event {} not found in {}", p.event, p.repository));
    }
    for (label, list) in [
        ("Missing shared mods", &plan.missing_regular),
        ("Missing server mods", &plan.missing_server),
        ("In both lists", &plan.overlaps),
    ] {
        if !list.is_empty() {
            r.blockers.push(format!("{label}: {}", list.join(", ")))
        }
    }
    if let Some(others) = arma_server::port_conflicts(&config.servers).get(&p.name) {
        r.notes.push(format!(
            "Shares ports with {}. Run separately.",
            others.join(", ")
        ))
    }
    r
}
