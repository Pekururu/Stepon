//! Discord webhook notifications for repository publishes and server crash alerts.
//! Uses pure-std HTTP for `http://` endpoints and the system `curl` binary (built into
//! Windows 10/11, Linux, and macOS) for `https://` webhooks, avoiding TLS crate bloat.

use std::{
    io::{Read, Write},
    net::TcpStream,
    process::{Command, Stdio},
    time::Duration,
};

use serde_json::json;

use crate::repo::{ChangelogEntry, Published};

fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GB", bytes as f64 / GIB)
    } else if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// Builds a Discord embed JSON body for a repository publish event.
pub fn build_publish_payload(
    repository: &str,
    published: &Published,
    changelog: Option<&ChangelogEntry>,
) -> String {
    let mut lines = vec![format!(
        "**Revision {}** · {} files · {}{}",
        published.revision,
        published.total_files,
        format_bytes(published.total_bytes),
        if published.signed {
            " · Ed25519 signed"
        } else {
            ""
        }
    )];
    if let Some(entry) = changelog {
        if !entry.note.is_empty() {
            lines.push(format!("> {}", entry.note));
        }
        if !entry.added_mods.is_empty() {
            lines.push(format!("**Added:** {}", entry.added_mods.join(", ")));
        }
        if !entry.updated_mods.is_empty() {
            lines.push(format!("**Updated:** {}", entry.updated_mods.join(", ")));
        }
        if !entry.removed_mods.is_empty() {
            lines.push(format!("**Removed:** {}", entry.removed_mods.join(", ")));
        }
    }
    json!({
        "username": "Stepon",
        "embeds": [{
            "title": format!("Repository Published: {repository}"),
            "description": lines.join("\n"),
            "color": 0xFFB547
        }]
    })
    .to_string()
}

/// Builds a Discord embed JSON body for a server crash / auto-restart alert.
pub fn build_crash_payload(server_name: &str, exit_code: Option<i32>, restarting: bool) -> String {
    let code = exit_code.map_or_else(|| "unknown".into(), |c| c.to_string());
    let detail = if restarting {
        format!("Process exited unexpectedly (code `{code}`). Auto-restarting now.")
    } else {
        format!("Process exited unexpectedly (code `{code}`). Auto-restart is disabled.")
    };
    json!({
        "username": "Stepon",
        "embeds": [{
            "title": format!("Server Alert: {server_name}"),
            "description": detail,
            "color": 0xE05252
        }]
    })
    .to_string()
}

/// Builds a Discord embed JSON body for a test webhook check from Settings.
pub fn build_test_payload() -> String {
    json!({
        "username": "Stepon",
        "embeds": [{
            "title": "Stepon Webhook Connected",
            "description": "Repository publish and server crash notifications are active.",
            "color": 0xFFB547
        }]
    })
    .to_string()
}

/// Sends a JSON payload via HTTP POST to `url`.
pub fn post_json(url: &str, json_body: &str) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("Webhook URL is empty".into());
    }
    if let Some(rest) = url.strip_prefix("http://") {
        return post_http_plain(rest, json_body);
    }
    if !url.starts_with("https://") {
        return Err("Webhook URL must start with https:// (or http://)".into());
    }
    post_via_curl(url, json_body)
}

fn post_http_plain(host_and_path: &str, json_body: &str) -> Result<(), String> {
    let (authority, path) = match host_and_path.find('/') {
        Some(idx) => (&host_and_path[..idx], &host_and_path[idx..]),
        None => (host_and_path, "/"),
    };
    let addr = if authority.contains(':') {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    };
    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("Could not connect to {addr}: {e}"))?;
    let timeout = Some(Duration::from_secs(10));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        json_body.len(),
        json_body
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Webhook write failed: {e}"))?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    let status_line = resp.lines().next().unwrap_or_default();
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if (200..300).contains(&code) {
        Ok(())
    } else {
        Err(format!("Webhook returned HTTP {code}"))
    }
}

fn post_via_curl(url: &str, json_body: &str) -> Result<(), String> {
    #[cfg(windows)]
    let program = "curl.exe";
    #[cfg(not(windows))]
    let program = "curl";

    let mut command = Command::new(program);
    command
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "10",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start {program} for webhook: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(json_body.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("Webhook request failed: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        Err(format!("Webhook failed: {}", err.trim()))
    }
}
