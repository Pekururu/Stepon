//! Lightweight Steam A2S_INFO query over UDP (zero extra dependencies) to show live
//! player count, map, mission, and ping for running Arma 3 servers before Stop/Restart.

use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

const A2S_INFO_REQUEST: &[u8] = b"\xff\xff\xff\xffTSource Engine Query\0";
const TIMEOUT: Duration = Duration::from_millis(900);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveServerInfo {
    pub ping_ms: u32,
    pub name: String,
    pub map: String,
    pub mission: String,
    pub players: u8,
    pub max_players: u8,
}

/// Queries an Arma 3 Dedicated Server's Steam query port (`game_port + 1` on localhost)
/// using Steam's `A2S_INFO` protocol (including challenge-response `0x41`).
pub fn query_local(game_port: u16) -> Option<LiveServerInfo> {
    let query_port = game_port.checked_add(1)?;
    let addr: SocketAddr = ([127, 0, 0, 1], query_port).into();
    query_addr(addr)
}

pub fn query_addr(addr: SocketAddr) -> Option<LiveServerInfo> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(TIMEOUT)).ok()?;
    socket.set_write_timeout(Some(TIMEOUT)).ok()?;

    let start = Instant::now();
    socket.send_to(A2S_INFO_REQUEST, addr).ok()?;
    let mut buf = [0u8; 2048];
    let (mut len, _) = socket.recv_from(&mut buf).ok()?;

    // Handle Steam A2S_INFO challenge response (header 0xFF 0xFF 0xFF 0xFF 0x41 + 4-byte token).
    if len >= 9 && buf[..4] == [0xff, 0xff, 0xff, 0xff] && buf[4] == 0x41 {
        let mut retry = Vec::with_capacity(A2S_INFO_REQUEST.len() + 4);
        retry.extend_from_slice(A2S_INFO_REQUEST);
        retry.extend_from_slice(&buf[5..9]);
        socket.send_to(&retry, addr).ok()?;
        let (n, _) = socket.recv_from(&mut buf).ok()?;
        len = n;
    }

    let ping_ms = start.elapsed().as_millis() as u32;
    parse_a2s_info(&buf[..len], ping_ms)
}

pub fn parse_a2s_info(packet: &[u8], ping_ms: u32) -> Option<LiveServerInfo> {
    if packet.len() < 7 || packet[..4] != [0xff, 0xff, 0xff, 0xff] || packet[4] != b'I' {
        return None;
    }
    let mut pos = 6; // skip header (5) + protocol byte (1)
    let name = read_cstr(packet, &mut pos)?;
    let map = read_cstr(packet, &mut pos)?;
    let _folder = read_cstr(packet, &mut pos)?;
    let mission = read_cstr(packet, &mut pos)?;
    if pos + 4 > packet.len() {
        return None;
    }
    pos += 2; // app_id (u16)
    let players = packet[pos];
    let max_players = packet[pos + 1];

    Some(LiveServerInfo {
        ping_ms,
        name,
        map,
        mission,
        players,
        max_players,
    })
}

fn read_cstr(packet: &[u8], pos: &mut usize) -> Option<String> {
    let rest = packet.get(*pos..)?;
    let nul = rest.iter().position(|&b| b == 0)?;
    let s = String::from_utf8_lossy(&rest[..nul]).into_owned();
    *pos += nul + 1;
    Some(s)
}
