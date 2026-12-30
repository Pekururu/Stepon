# Stepoff Repository Format Specification (Schema v1)

A static, cross-platform, high-speed mod synchronization format designed for **Stepon** (publisher) and **Stepoff** (client). Works over any static HTTP(S) server (nginx, Caddy, Apache, IIS, S3/R2) that supports standard HTTP `Range` requests — no server-side daemon or Java required.

Uses the hidden **`.stepoff-repo/`** directory inside each repository and the **`.sorepo`** extension for exported standalone auto-config files (avoiding any clash with Stepoff's own `.stepoff` launcher config files).

## Directory Layout

Every published repository directory `<repo>/` contains normal Arma 3 mod folders alongside a single hidden `.stepoff-repo/` metadata directory:

```text
<repo>/
  @Main_Mods/
  @Main_Core/
  ...
  .stepoff-repo/
    autoconfig.json           # Full Arma3Sync-style client auto-config (URL, auth, mirrors, servers, launch options, default event)
    repo.json                 # Lightweight revision & integrity root (~1 KB)
    repo.sig                  # Optional Ed25519 signature over raw repo.json bytes (128 hex chars)
    manifest.json             # Sorted file list with BLAKE3 hashes
    manifest.json.gz          # Gzip-compressed copy of manifest.json
    events.json               # Addon groups & events (required, default-on optional, opt-in optional mods)
    changelogs.json           # Revision history (newest first)
    chunks/
      <file_blake3>.chunks    # Compact binary FastCDC chunk map for files >= threshold
```

With **Leave auth secrets and server passwords out of the published files**, `auth` and every `servers[].password` are empty in the published `autoconfig.json` and `repo.json`. An exported `.sorepo` keeps them.

Publishing without any change keeps the current revision, so clients don't fetch the metadata again. Entries whose name starts with a dot, such as the lock file `.stepon-publish.lock`, are never part of a repository.

Admins can also export `.stepoff-repo/autoconfig.json` as `<RepoName>.sorepo` for one-click drag-and-drop import into Stepoff, or share the direct URL `https://mods.example.org/Main/.stepoff-repo/autoconfig.json`.

---

## Cryptographic Trust Chain

When an Ed25519 signing key is configured on the server:

1. `repo.sig` contains the 64-byte Ed25519 signature (128 lowercase hex characters + trailing `\n`) over the **exact raw bytes** of `repo.json`.
2. `repo.json` embeds the 32-byte Ed25519 `public_key` (64 lowercase hex chars) and commits to the **BLAKE3** hashes of `autoconfig.json`, `manifest.json`, `manifest.json.gz`, `events.json`, and `changelogs.json`.
3. `manifest.json` commits to the **BLAKE3** hash of every mod file (`blake3`) and every chunk map (`chunks_blake3`).
4. Each `.chunks` file commits to the **BLAKE3** hash of every individual byte range of its file.

Verifying a single 64-byte Ed25519 signature authenticates the entire repository, allowing safe downloads over plain HTTP or untrusted mirrors.

---

## File Schemas

### 1. `.stepoff-repo/autoconfig.json` (and standalone `*.sorepo`)

Full Arma3Sync-style auto-configuration for one-paste or drag-and-drop client setup:

```json
{
  "schema": 1,
  "name": "Main",
  "base_url": "https://mods.example.org/Main",
  "repo_url": "https://mods.example.org/Main/.stepoff-repo/repo.json",
  "mirrors": [
    "https://eu-mirror.example.org/Main"
  ],
  "auth": {
    "kind": "basic",
    "username": "member",
    "password": "secret"
  },
  "max_connections": 6,
  "public_key": "0123456789abcdef...",
  "default_event": "Saturday Op",
  "extra_local": [
    "userconfig"
  ],
  "launch_options": {
    "extra_params": ["-noSplash", "-skipIntro"],
    "enable_ht": true,
    "huge_pages": false,
    "file_patching": false,
    "malloc": ""
  },
  "servers": [
    {
      "name": "Main Server",
      "host": "arma.example.org",
      "port": 2302,
      "password": "",
      "event": "Saturday Op",
      "teamspeak_url": "ts3server://ts.example.org"
    }
  ]
}
```

- `auth` is omitted for open/public repositories (`kind` is `"basic"` or `"bearer"`).
- `public_key` is omitted when the repository is unsigned.
- `default_event` tells Stepoff which event (and its auto-selected mods) to select by default on first import.
- `servers[].event` binds a favorite server directly to an event so clicking a server auto-selects its mods.

### 2. `.stepoff-repo/repo.json`

Lightweight update check & cryptographic root:

```json
{
  "schema": 1,
  "name": "Main",
  "revision": 42,
  "built_at": "2026-12-29T22:30:00Z",
  "total_files": 2841,
  "total_bytes": 48318382080,
  "base_url": "https://mods.example.org/Main",
  "mirrors": ["https://eu-mirror.example.org/Main"],
  "max_connections": 6,
  "default_event": "Saturday Op",
  "servers": [
    { "name": "Main Server", "host": "arma.example.org", "port": 2302, "password": "", "event": "Saturday Op" }
  ],
  "extra_local": ["userconfig"],
  "public_key": "0123456789abcdef...",
  "chunks": {
    "algorithm": "fastcdc-2020",
    "level": 1,
    "min_size": 131072,
    "avg_size": 524288,
    "max_size": 2097152,
    "threshold": 2097152
  },
  "autoconfig": {
    "path": "autoconfig.json",
    "blake3": "..."
  },
  "manifest": {
    "path": "manifest.json",
    "gzip": "manifest.json.gz",
    "blake3": "...",
    "gzip_blake3": "...",
    "bytes": 412890,
    "gzip_bytes": 84120
  },
  "events": {
    "path": "events.json",
    "blake3": "..."
  },
  "changelogs": {
    "path": "changelogs.json",
    "blake3": "..."
  }
}
```

### 3. `.stepoff-repo/events.json` (Addon Groups & Auto-Selected Event Mods)

Supports reusable **Addon Groups** and **Events** with three distinct mod states (matching enhanced Arma3Sync forks):

- **`groups` + `required`**: Mandatory mods (locked ON when the event is active).
- **`optional_default_on`**: Optional mods that are **auto-selected ON by default** when a user chooses the event, while still allowing the user to uncheck them.
- **`optional`**: Opt-in optional mods (OFF by default).

```json
{
  "schema": 1,
  "default_event": "Saturday Op",
  "addon_groups": [
    {
      "name": "Core",
      "description": "Mods every event needs",
      "mods": ["@ace", "@ACRE2", "@ALIVE", "@CBA_A3"]
    },
    {
      "name": "Main",
      "description": "Standard modpack",
      "mods": ["@Main_Mods", "@Main_Core", "@Main_Terrain"]
    }
  ],
  "events": [
    {
      "name": "Saturday Op",
      "description": "Weekly operation",
      "server": "Main Server",
      "groups": ["Core", "Main"],
      "required": [],
      "optional_default_on": ["Main_Optional/@dui_gui", "Main_Optional/@HMD"],
      "optional": ["Main_Optional/@Better_Inventory"]
    }
  ]
}
```

### 4. `.stepoff-repo/manifest.json` (and `manifest.json.gz`)

```json
{
  "schema": 1,
  "revision": 42,
  "files": [
    {
      "path": "@Main_Mods/Addons/burn_em.pbo",
      "size": 14829104,
      "blake3": "9f86d081...",
      "mtime": 1767042000,
      "chunks_blake3": "4b227777..."
    }
  ]
}
```

- `files` is sorted lexicographically by POSIX `path` (`/` separators, never leading `/`, never `..`).
- `chunks_blake3` is present iff `size >= repo.chunks.threshold` (2 MiB by default).

### 5. `.stepoff-repo/chunks/<file_blake3>.chunks` (Binary Format)

All integers are **little-endian**:

| Offset | Size | Field | Value |
|---|---|---|---|
| `0` | 4 | `magic` | ASCII `"STCK"` (`[0x53, 0x54, 0x43, 0x4B]`) |
| `4` | 1 | `version` | `1` |
| `5` | 3 | `reserved` | `[0, 0, 0]` |
| `8` | 4 | `chunk_count` | `u32` number of chunks |
| `12` | `36 * N` | `chunks` | Repeated `N` times: `length: u32` + `blake3: [u8; 32]` |

Chunk boundaries use **FastCDC 2020** (`fastcdc::v2020`, `Normalization::Level1`, `min = 131072`, `avg = 524288`, `max = 2097152`, seed = `0`).

### 6. `.stepoff-repo/changelogs.json`

```json
{
  "schema": 1,
  "entries": [
    {
      "revision": 42,
      "built_at": "2026-12-29T22:30:00Z",
      "note": "Updated ACE & Weather Plus",
      "added_mods": [],
      "updated_mods": ["@Main_Mods"],
      "removed_mods": [],
      "added_files": 2,
      "updated_files": 9,
      "removed_files": 1,
      "total_bytes": 48318382080
    }
  ]
}
```

---

## Client Sync Algorithm (for Stepoff)

1. Import from `autoconfig.json` URL or dragged `.sorepo` file (stores `base_url`, `mirrors`, `auth`, `max_connections`, `public_key`, `servers`, `launch_options`, `default_event`).
2. Fetch `<base_url>/.stepoff-repo/repo.json` (and `repo.sig` if signed). Verify Ed25519 signature against pinned/TOFU `public_key`.
3. Fetch `events.json` (verify BLAKE3 against `repo.events.blake3`), auto-select `default_event` (or the user's selected event/server), expanding `groups` + `required` (locked ON) and `optional_default_on` (pre-checked ON).
4. Fetch `manifest.json.gz` (verify BLAKE3 against `repo.manifest.gzip_blake3`) and diff against local files (preserving `extra_local`).
5. For large changed files that already exist locally (`chunks_blake3` present), fetch `.stepoff-repo/chunks/<blake3>.chunks`, run FastCDC-2020 on the local outdated file, fetch only missing byte ranges via HTTP `Range` requests, verify full-file `blake3`, and atomically swap into place.
