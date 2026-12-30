//! Pure-std BattlEye RCon v2 UDP client for graceful Arma 3 server `#shutdown`,
//! global broadcasts (`say -1 ...`), and live player queries (`players`).

use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

use crate::config::ServerProfile;

const TIMEOUT: Duration = Duration::from_millis(1200);

/// Returns the BattlEye RCon UDP port for a server profile (`rcon_port` if set, else `port + 4`).
pub fn resolve_port(profile: &ServerProfile) -> u16 {
    if profile.rcon_port > 0 {
        profile.rcon_port
    } else {
        profile.port.saturating_add(4)
    }
}

/// Standard IEEE 802.3 CRC-32 (used by BattlEye RCon packet headers).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Encodes a BattlEye RCon packet: `"BE" + CRC32([0xFF, payload...]) + 0xFF + payload`.
pub fn encode_packet(payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + payload.len());
    body.push(0xff);
    body.extend_from_slice(payload);
    let checksum = crc32(&body);
    let mut pkt = Vec::with_capacity(6 + body.len());
    pkt.extend_from_slice(b"BE");
    pkt.extend_from_slice(&checksum.to_le_bytes());
    pkt.extend_from_slice(&body);
    pkt
}

/// Decodes and validates a BattlEye RCon packet, returning its payload after `0xFF`.
pub fn decode_packet(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() < 7 || &raw[0..2] != b"BE" || raw[6] != 0xff {
        return None;
    }
    let expected = u32::from_le_bytes(raw[2..6].try_into().ok()?);
    if crc32(&raw[6..]) != expected {
        return None;
    }
    Some(&raw[7..])
}

/// Logs in to a local BattlEye RCon server on `127.0.0.1:<port>` and executes `command`.
pub fn send_local(port: u16, password: &str, command: &str) -> Result<String, String> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    send_command(addr, password, command)
}

/// Logs in to BattlEye RCon at `addr` and executes `command`, returning the server response.
pub fn send_command(addr: SocketAddr, password: &str, command: &str) -> Result<String, String> {
    if password.trim().is_empty() {
        return Err("Set the RCon password on this server profile first".into());
    }
    let socket =
        UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Could not open RCon UDP socket: {e}"))?;
    socket
        .set_read_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    socket
        .set_write_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;

    // 1. Login packet: [0x00, password...]
    let mut login = Vec::with_capacity(1 + password.len());
    login.push(0x00);
    login.extend_from_slice(password.as_bytes());
    socket
        .send_to(&encode_packet(&login), addr)
        .map_err(|e| format!("RCon send failed: {e}"))?;

    let mut buf = [0u8; 4096];
    let (len, _) = socket
        .recv_from(&mut buf)
        .map_err(|e| format!("No RCon reply from {addr}: {e}"))?;
    let reply = decode_packet(&buf[..len])
        .ok_or_else(|| "Invalid BattlEye RCon login packet".to_owned())?;
    if reply.len() < 2 || reply[0] != 0x00 {
        return Err("Unexpected RCon login response".into());
    }
    if reply[1] != 0x01 {
        return Err("RCon authentication rejected (wrong password)".into());
    }

    // 2. Command packet: [0x01, seq=0, command...]
    let seq = 0u8;
    let mut cmd_payload = Vec::with_capacity(2 + command.len());
    cmd_payload.push(0x01);
    cmd_payload.push(seq);
    cmd_payload.extend_from_slice(command.as_bytes());
    socket
        .send_to(&encode_packet(&cmd_payload), addr)
        .map_err(|e| format!("RCon command send failed: {e}"))?;

    // 3. Collect single- or multi-packet response while ACKing any server messages (0x02).
    let deadline = Instant::now() + TIMEOUT;
    let mut multi: Option<Vec<Option<Vec<u8>>>> = None;
    let mut single = Vec::new();
    let mut got_reply = false;

    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let _ = socket.set_read_timeout(Some(remaining.max(Duration::from_millis(50))));
        let Ok((n, _)) = socket.recv_from(&mut buf) else {
            break;
        };
        let Some(payload) = decode_packet(&buf[..n]) else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }
        match payload[0] {
            0x02 if payload.len() >= 2 => {
                // Server console/chat message: ACK with [0x02, msg_seq].
                let _ = socket.send_to(&encode_packet(&[0x02, payload[1]]), addr);
            }
            0x01 if payload.len() >= 2 && payload[1] == seq => {
                got_reply = true;
                let data = &payload[2..];
                if data.len() >= 3 && data[0] == 0x00 {
                    // Multi-packet header: [0x00, total_packets, packet_index, bytes...]
                    let total = data[1] as usize;
                    let idx = data[2] as usize;
                    if total > 0 && idx < total {
                        let slots = multi.get_or_insert_with(|| vec![None; total]);
                        if slots.len() == total {
                            slots[idx] = Some(data[3..].to_vec());
                            if slots.iter().all(Option::is_some) {
                                break;
                            }
                        }
                    }
                } else {
                    single.extend_from_slice(data);
                    break;
                }
            }
            _ => {}
        }
    }

    if let Some(slots) = multi {
        let mut combined = Vec::new();
        for part in slots.into_iter().flatten() {
            combined.extend_from_slice(&part);
        }
        return Ok(String::from_utf8_lossy(&combined).trim().to_owned());
    }
    if got_reply {
        Ok(String::from_utf8_lossy(&single).trim().to_owned())
    } else {
        // Commands like `#shutdown` or `say -1` may not emit a textual body.
        Ok(String::new())
    }
}
