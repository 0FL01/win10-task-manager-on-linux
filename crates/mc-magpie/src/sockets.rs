/* crates/mc-magpie/src/sockets.rs
 *
 * Copyright 2026 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Per-process TCP throughput without privileges, used when magpie has no per-process network
//! data (nethogs missing or without capture permissions).
//!
//! The kernel reports byte counters of every TCP socket to any user through netlink `sock_diag`
//! (`tcp_info.tcpi_bytes_acked` / `tcpi_bytes_received`, as shown by `ss -ti`). Sockets are matched
//! to processes through `/proc/<pid>/fd`, which is readable for the user's own processes only.
//! UDP sockets have no byte counters, so QUIC/HTTP3 traffic is not counted. Runs on the gatherer
//! thread.

use std::collections::{HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};

use magpie_types::processes::Process;

const NETLINK_SOCK_DIAG: libc::c_int = 4;
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const TCPDIAG_GETSOCK: u16 = 18;
const COMPAT_RETRY: Duration = Duration::from_secs(30);
const COMPAT_RECV_DEADLINE: Duration = Duration::from_secs(2);
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const INET_DIAG_INFO: u16 = 2;
const NLMSG_HDR: usize = 16;
/// `struct inet_diag_msg`
const DIAG_MSG_LEN: usize = 72;
const DIAG_MSG_UID: usize = 64;
const DIAG_MSG_INODE: usize = 68;
/// Offsets in `struct tcp_info` (stable ABI, Linux ≥ 4.2)
const TCPI_BYTES_ACKED: usize = 120;
const TCPI_BYTES_RECEIVED: usize = 128;

/// `inet_diag_sockid` inside `inet_diag_msg`: source port (big endian) and source and destination
/// addresses (16 bytes each)
const DIAG_MSG_SPORT: usize = 4;
const DIAG_MSG_SRC: usize = 8;
const TCP_LISTEN: u8 = 10;
const DIAG_MSG_DST: usize = 24;

/// Counters of one TCP socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpSocket {
    pub inode: u64,
    pub uid: u32,
    pub sent: u64,
    pub received: u64,
    /// Both ends on this machine (127.0.0.0/8, ::1, ::ffff:127.0.0.0/104)
    pub loopback: bool,
    pub listening: bool,
    pub local_port: u16,
}

fn is_loopback(family: u8, addr: &[u8]) -> bool {
    if family == libc::AF_INET as u8 {
        addr[0] == 127
    } else {
        addr[..15].iter().all(|b| *b == 0) && addr[15] == 1
            || addr[..10].iter().all(|b| *b == 0)
                && addr[10] == 0xff
                && addr[11] == 0xff
                && addr[12] == 127
    }
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    buf.get(at..at + 4)
        .map(|b| u32::from_ne_bytes(b.try_into().unwrap()))
}

fn u64_at(buf: &[u8], at: usize) -> Option<u64> {
    buf.get(at..at + 8)
        .map(|b| u64::from_ne_bytes(b.try_into().unwrap()))
}

fn u16_at(buf: &[u8], at: usize) -> Option<u16> {
    buf.get(at..at + 2)
        .map(|b| u16::from_ne_bytes(b.try_into().unwrap()))
}

/// Parses one netlink datagram of `SOCK_DIAG_BY_FAMILY` replies. Returns `true` at `NLMSG_DONE`.
pub fn parse_replies(buf: &[u8], out: &mut Vec<TcpSocket>) -> io::Result<bool> {
    parse_replies_for(buf, out, SOCK_DIAG_BY_FAMILY, false)
}

/// The compatibility dump is accepted only when its whole multipart response is
/// consistent. Any unexpected result falls back to the existing per-family dumps.
fn parse_replies_for(
    buf: &[u8],
    out: &mut Vec<TcpSocket>,
    reply_kind: u16,
    strict: bool,
) -> io::Result<bool> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid sock_diag dump");
    let mut at = 0;
    while at + NLMSG_HDR <= buf.len() {
        let len = u32_at(buf, at).unwrap_or(0) as usize;
        let kind = u16_at(buf, at + 4).unwrap_or(0);
        if len < NLMSG_HDR || at + len > buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "truncated netlink message",
            ));
        }
        if strict
            && (u32_at(buf, at + 8) != Some(1)
                || u16_at(buf, at + 6).unwrap_or_default() & libc::NLM_F_DUMP_INTR as u16 != 0)
        {
            return Err(invalid());
        }
        match kind {
            NLMSG_DONE => {
                if strict {
                    if len < NLMSG_HDR + 4 || at + align4(len) != buf.len() {
                        return Err(invalid());
                    }
                    let status = u32_at(buf, at + NLMSG_HDR).unwrap_or_default() as i32;
                    if status != 0 {
                        return Err(invalid());
                    }
                }
                return Ok(true);
            }
            NLMSG_ERROR => {
                let errno = u32_at(buf, at + NLMSG_HDR).unwrap_or(0) as i32;
                if strict && (len < NLMSG_HDR + 4 || errno >= 0) {
                    return Err(invalid());
                }
                return Err(io::Error::from_raw_os_error(
                    errno.checked_neg().ok_or_else(invalid)?,
                ));
            }
            k if k == reply_kind => {
                let msg = &buf[at + NLMSG_HDR..at + len];
                if msg.len() >= DIAG_MSG_LEN {
                    let family = msg[0];
                    if strict && family != libc::AF_INET as u8 && family != libc::AF_INET6 as u8 {
                        return Err(invalid());
                    }
                    let src = &msg[DIAG_MSG_SRC..DIAG_MSG_SRC + 16];
                    let dst = &msg[DIAG_MSG_DST..DIAG_MSG_DST + 16];
                    let mut socket = TcpSocket {
                        inode: u32_at(msg, DIAG_MSG_INODE).unwrap_or(0) as u64,
                        uid: u32_at(msg, DIAG_MSG_UID).unwrap_or(0),
                        sent: 0,
                        received: 0,
                        loopback: is_loopback(family, src) && is_loopback(family, dst),
                        listening: msg[1] == TCP_LISTEN,
                        local_port: u16::from_be_bytes([
                            msg[DIAG_MSG_SPORT],
                            msg[DIAG_MSG_SPORT + 1],
                        ]),
                    };
                    let mut attr = align4(DIAG_MSG_LEN);
                    while attr + 4 <= msg.len() {
                        let attr_len = u16_at(msg, attr).unwrap_or(0) as usize;
                        let attr_kind = u16_at(msg, attr + 2).unwrap_or(0);
                        if attr_len < 4 || attr + attr_len > msg.len() {
                            if strict {
                                return Err(invalid());
                            }
                            break;
                        }
                        if attr_kind == INET_DIAG_INFO {
                            let info = &msg[attr + 4..attr + attr_len];
                            socket.sent = u64_at(info, TCPI_BYTES_ACKED).unwrap_or(0);
                            socket.received = u64_at(info, TCPI_BYTES_RECEIVED).unwrap_or(0);
                        }
                        attr += align4(attr_len);
                    }
                    if strict && attr != msg.len() {
                        return Err(invalid());
                    }
                    if socket.inode != 0 {
                        out.push(socket);
                    }
                } else if strict {
                    return Err(invalid());
                }
            }
            _ if strict => return Err(invalid()),
            _ => {}
        }
        at += align4(len);
    }
    if strict && at != buf.len() {
        return Err(invalid());
    }
    Ok(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DumpRequest {
    Family(u8),
    Both,
}

/// Linux's TCPDIAG_GETSOCK compatibility dump translates the legacy request to
/// `inet_diag_req_v2` with AF_UNSPEC. Both families share the same TCP hash tables,
/// so it traverses them once instead of issuing two independent dumps. Source:
/// linux net/ipv4/inet_diag.c, inet_diag_dump_compat and inet_diag_dump_icsk.
fn tcp_request(kind: DumpRequest) -> ([u8; NLMSG_HDR + 60], usize, u16) {
    let mut req = [0u8; NLMSG_HDR + 60];
    let (size, message_type) = match kind {
        DumpRequest::Family(family) => {
            req[16] = family;
            req[17] = libc::IPPROTO_TCP as u8;
            req[18] = 1 << (INET_DIAG_INFO - 1);
            req[20..24].copy_from_slice(&u32::MAX.to_ne_bytes());
            (NLMSG_HDR + 56, SOCK_DIAG_BY_FAMILY)
        }
        DumpRequest::Both => {
            // Legacy inet_diag_req: 4-byte prefix, 48-byte socket ID, states, dbs.
            req[16] = libc::AF_UNSPEC as u8;
            req[19] = 1 << (INET_DIAG_INFO - 1);
            req[68..72].copy_from_slice(&u32::MAX.to_ne_bytes());
            (NLMSG_HDR + 60, TCPDIAG_GETSOCK)
        }
    };
    req[0..4].copy_from_slice(&(size as u32).to_ne_bytes());
    req[4..6].copy_from_slice(&message_type.to_ne_bytes());
    let flags = (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16;
    req[6..8].copy_from_slice(&flags.to_ne_bytes());
    req[8..12].copy_from_slice(&1u32.to_ne_bytes());
    (req, size, message_type)
}

fn kernel_peer(peer: &libc::sockaddr_nl, len: libc::socklen_t) -> bool {
    len as usize >= std::mem::size_of::<libc::sockaddr_nl>()
        && peer.nl_family == libc::AF_NETLINK as libc::sa_family_t
        && peer.nl_pid == 0
        && peer.nl_groups == 0
}

/// The new route must not get stuck waiting forever for a nonterminal or
/// unsolicited multipart response. This doesn't change timeout behavior of the
/// legacy route. The kernel's synchronous sendto itself is unchanged.
fn recv_compat(fd: libc::c_int, buf: &mut [u8], deadline: Instant) -> io::Result<usize> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let timeout = remaining.as_millis().max(1).min(i32::MAX as u128) as i32;
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: fd is borrowed from dump_tcp; poll and recvfrom write only the
        // initialized local structures and caller's valid buffer.
        unsafe {
            let ready = libc::poll(&mut pollfd, 1, timeout);
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if ready == 0 {
                continue;
            }
            if pollfd.revents & libc::POLLIN == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut peer: libc::sockaddr_nl = std::mem::zeroed();
            let mut peer_len = std::mem::size_of_val(&peer) as libc::socklen_t;
            let n = libc::recvfrom(
                fd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                libc::MSG_TRUNC | libc::MSG_DONTWAIT,
                (&mut peer as *mut libc::sockaddr_nl).cast(),
                &mut peer_len,
            );
            if n < 0 {
                let error = io::Error::last_os_error();
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    continue;
                }
                return Err(error);
            }
            if n == 0 || n as usize > buf.len() || !kernel_peer(&peer, peer_len) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(n as usize);
        }
    }
}

/// All TCP sockets requested by one netlink dump, with their counters.
fn dump_tcp(kind: DumpRequest, out: &mut Vec<TcpSocket>) -> io::Result<()> {
    // SAFETY: plain socket syscalls on a descriptor owned by this function
    unsafe {
        let fd = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            NETLINK_SOCK_DIAG,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let (req, req_len, reply_kind) = tcp_request(kind);
            let strict = kind == DumpRequest::Both;

            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            addr.nl_family = libc::AF_NETLINK as u16;
            let sent = libc::sendto(
                fd,
                req.as_ptr().cast(),
                req_len,
                0,
                (&addr as *const libc::sockaddr_nl).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as u32,
            );
            if sent < 0 {
                return Err(io::Error::last_os_error());
            }
            if strict && sent as usize != req_len {
                return Err(io::ErrorKind::WriteZero.into());
            }
            let mut buf = vec![0u8; 64 * 1024];
            if strict {
                let deadline = Instant::now() + COMPAT_RECV_DEADLINE;
                loop {
                    let n = recv_compat(fd, &mut buf, deadline)?;
                    if parse_replies_for(&buf[..n], out, reply_kind, true)? {
                        return Ok(());
                    }
                }
            }
            loop {
                let n = libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0);
                if n < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                if n == 0 || parse_replies(&buf[..n as usize], out)? {
                    return Ok(());
                }
            }
        })();
        libc::close(fd);
        result
    }
}

/// Never expose records from a failed dump. Temporarily use the original path
/// after compatibility errors, then retry the optimization without skipping any
/// samples. This also avoids three expensive scans every interval on a kernel
/// with a consistently interrupted compatibility dump.
fn dump_snapshot_with(
    now: Instant,
    retry_at: &mut Option<Instant>,
    out: &mut Vec<TcpSocket>,
    mut dump: impl FnMut(DumpRequest, &mut Vec<TcpSocket>) -> io::Result<()>,
) -> io::Result<()> {
    let start = out.len();
    if retry_at.is_none_or(|deadline| now >= deadline) {
        let result = dump(DumpRequest::Both, out);
        if result.is_ok() {
            let mut inodes = HashSet::with_capacity(out.len() - start);
            if out[start..].iter().all(|row| inodes.insert(row.inode)) {
                *retry_at = None;
                return Ok(());
            }
        }
        // A socket can appear twice if the kernel's hash walk raced a state
        // transition. Do not silently duplicate its delta in the combined path.
        out.truncate(start);
        *retry_at = Some(now + COMPAT_RETRY);
    }
    for family in [libc::AF_INET as u8, libc::AF_INET6 as u8] {
        if let Err(error) = dump(DumpRequest::Family(family), out) {
            out.truncate(start);
            return Err(error);
        }
    }
    Ok(())
}

/// Socket inode of every file descriptor seen so far, per process. Only new descriptor numbers
/// are resolved with `readlink`; the cache is dropped every `FD_CACHE_ROUNDS` scans so reused
/// descriptor numbers are picked up.
#[derive(Default)]
struct FdCache {
    /// pid → (fd → socket inode, 0 for other files)
    fds: HashMap<u32, HashMap<u32, u64>>,
    scans: u32,
}

const FD_CACHE_ROUNDS: u32 = 15;

fn socket_inode(link: &std::path::Path) -> u64 {
    link.to_str()
        .and_then(|t| t.strip_prefix("socket:["))
        .and_then(|t| t.strip_suffix(']'))
        .and_then(|t| t.parse::<u64>().ok())
        .unwrap_or(0)
}

impl FdCache {
    /// `socket inode → pid` for the sockets in `wanted`, scanning processes in `pids` order and
    /// stopping once all are found.
    fn find_owners(
        &mut self,
        pids: impl Iterator<Item = u32>,
        wanted: &HashSet<u64>,
        owners: &mut HashMap<u64, u32>,
    ) {
        self.scans += 1;
        if self.scans.is_multiple_of(FD_CACHE_ROUNDS) {
            self.fds.clear();
        }
        let mut missing = wanted.len();
        for pid in pids {
            if missing == 0 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                self.fds.remove(&pid);
                continue;
            };
            let cached = self.fds.entry(pid).or_default();
            let mut present = HashSet::with_capacity(cached.len());
            for entry in entries.flatten() {
                let Some(fd) = entry
                    .file_name()
                    .to_str()
                    .and_then(|n| n.parse::<u32>().ok())
                else {
                    continue;
                };
                present.insert(fd);
                let inode = *cached.entry(fd).or_insert_with(|| {
                    std::fs::read_link(entry.path()).map_or(0, |l| socket_inode(&l))
                });
                if inode != 0 && wanted.contains(&inode) && owners.insert(inode, pid).is_none() {
                    missing -= 1;
                }
            }
            cached.retain(|fd, _| present.contains(fd));
        }
    }

    fn retain(&mut self, alive: impl Fn(u32) -> bool) {
        self.fds.retain(|pid, _| alive(*pid));
    }
}

/// Turns socket counters into per-process rates between calls.
#[derive(Default)]
pub struct SocketTraffic {
    last: HashMap<u64, (u64, u64)>,
    owners: HashMap<u64, u32>,
    /// Bound retries for sockets whose owner was not found. The process map can
    /// be stale at startup (or a PID can appear between the two collectors), so
    /// a failed attribution is not a permanent negative.
    unowned: HashMap<u64, Instant>,
    fd_cache: FdCache,
    last_time: Option<Instant>,
    uid: Option<u32>,
    compat_retry_at: Option<Instant>,
}

impl SocketTraffic {
    /// Sets `usage_stats.network_usage` (bytes/s) of `processes` from TCP sockets. Returns `false`
    /// when socket diagnostics are unavailable (the values are left untouched).
    pub fn sample(&mut self, processes: &mut HashMap<u32, Process>) -> bool {
        let now = Instant::now();
        let mut sockets = Vec::with_capacity(self.last.len().max(64));
        let mut dump = crate::profile::Span::new(crate::profile::Phase::SocketDump);
        if let Err(e) = dump_snapshot_with(now, &mut self.compat_retry_at, &mut sockets, dump_tcp) {
            log::debug!(target: "TaskManager::Sockets", "sock_diag unavailable: {e}");
            return false;
        }
        dump.items(sockets.len());
        drop(dump);
        // SAFETY: getuid has no preconditions
        let uid = *self.uid.get_or_insert_with(|| unsafe { libc::getuid() });

        let elapsed = self.last_time.map(|t| now.duration_since(t).as_secs_f32());
        self.last_time = Some(now);

        // Loopback connections count for the client only: an app talking to a local proxy shows
        // its traffic, the proxy's accepting side does not count it again (its own outbound
        // connections carry the real network traffic)
        let listen_ports: HashSet<u16> = sockets
            .iter()
            .filter(|s| s.listening)
            .map(|s| s.local_port)
            .collect();

        // Bytes moved per socket since the previous call; sockets seen for the first time count
        // fully except on the first call (no baseline yet)
        let mut deltas: Vec<(u64, u64)> = vec![];
        let mut current = HashMap::with_capacity(sockets.len());
        for s in &sockets {
            let total = (s.sent, s.received);
            current.insert(s.inode, total);
            let server_side = s.loopback && listen_ports.contains(&s.local_port);
            if (uid != 0 && s.uid != uid) || server_side {
                continue;
            }
            let moved = match self.last.get(&s.inode) {
                Some(&(sent, received)) => {
                    s.sent.saturating_sub(sent) + s.received.saturating_sub(received)
                }
                None if elapsed.is_some() => s.sent + s.received,
                None => 0,
            };
            if moved > 0 {
                deltas.push((s.inode, moved));
            }
        }
        self.last = current;
        self.owners
            .retain(|inode, pid| self.last.contains_key(inode) && processes.contains_key(pid));
        self.unowned.retain(|inode, since| {
            self.last.contains_key(inode) && now.duration_since(*since) < Duration::from_secs(2)
        });

        let Some(elapsed) = elapsed.filter(|e| *e > 0.) else {
            return true;
        };

        let unknown: HashSet<u64> = deltas
            .iter()
            .map(|(inode, _)| *inode)
            .filter(|inode| !self.owners.contains_key(inode) && !self.unowned.contains_key(inode))
            .collect();
        if !unknown.is_empty() {
            let mut profile = crate::profile::Span::new(crate::profile::Phase::SocketOwners);
            profile.items(unknown.len());
            // Processes that owned sockets before are the likeliest owners of new ones
            let previous: HashSet<u32> = self.owners.values().copied().collect();
            let order = previous.iter().copied().chain(
                processes
                    .keys()
                    .copied()
                    .filter(|pid| !previous.contains(pid)),
            );
            self.fd_cache.retain(|pid| processes.contains_key(&pid));
            self.fd_cache.find_owners(order, &unknown, &mut self.owners);
            self.unowned.extend(
                unknown
                    .into_iter()
                    .filter(|inode| !self.owners.contains_key(inode))
                    .map(|inode| (inode, now)),
            );
        }

        let mut per_pid: HashMap<u32, u64> = HashMap::new();
        for (inode, moved) in deltas {
            if let Some(pid) = self.owners.get(&inode) {
                *per_pid.entry(*pid).or_default() += moved;
            }
        }
        for (pid, process) in processes.iter_mut() {
            process.usage_stats.network_usage =
                per_pid.get(pid).map_or(0., |b| *b as f32 / elapsed);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Mutex;

    // Live fixtures are attributed to the whole test process (one PID), not
    // just the sockets each test owns. Prevent parallel fixture traffic from
    // contaminating another test's byte deltas in libtest's default mode.
    static LIVE_SOCKET_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reply(inode: u32, uid: u32, acked: u64, received: u64) -> Vec<u8> {
        let mut info = vec![0u8; 140];
        info[TCPI_BYTES_ACKED..TCPI_BYTES_ACKED + 8].copy_from_slice(&acked.to_ne_bytes());
        info[TCPI_BYTES_RECEIVED..TCPI_BYTES_RECEIVED + 8].copy_from_slice(&received.to_ne_bytes());
        let mut msg = vec![0u8; DIAG_MSG_LEN];
        msg[DIAG_MSG_UID..DIAG_MSG_UID + 4].copy_from_slice(&uid.to_ne_bytes());
        msg[DIAG_MSG_INODE..DIAG_MSG_INODE + 4].copy_from_slice(&inode.to_ne_bytes());
        msg.extend_from_slice(&((info.len() + 4) as u16).to_ne_bytes());
        msg.extend_from_slice(&INET_DIAG_INFO.to_ne_bytes());
        msg.extend_from_slice(&info);
        let mut out = vec![0u8; NLMSG_HDR];
        out[0..4].copy_from_slice(&((NLMSG_HDR + msg.len()) as u32).to_ne_bytes());
        out[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        out.extend_from_slice(&msg);
        out
    }

    #[test]
    fn parses_counters_and_done() {
        let mut buf = reply(42, 1000, 1500, 9000);
        buf.extend(reply(43, 0, 1, 2));
        let mut done = vec![0u8; NLMSG_HDR + 4];
        done[0..4].copy_from_slice(&((NLMSG_HDR + 4) as u32).to_ne_bytes());
        done[4..6].copy_from_slice(&NLMSG_DONE.to_ne_bytes());
        buf.extend(done);
        let mut out = vec![];
        assert!(parse_replies(&buf, &mut out).unwrap());
        assert_eq!(
            out,
            [
                TcpSocket {
                    inode: 42,
                    uid: 1000,
                    sent: 1500,
                    received: 9000,
                    loopback: false,
                    listening: false,
                    local_port: 0
                },
                TcpSocket {
                    inode: 43,
                    uid: 0,
                    sent: 1,
                    received: 2,
                    loopback: false,
                    listening: false,
                    local_port: 0
                }
            ]
        );
    }

    fn compat_record(inode: u32, family: u8, state: u8, src: [u8; 16], dst: [u8; 16]) -> Vec<u8> {
        let mut bytes = reply(inode, 1000, 123, 456);
        bytes[4..6].copy_from_slice(&TCPDIAG_GETSOCK.to_ne_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_ne_bytes());
        bytes[NLMSG_HDR] = family;
        bytes[NLMSG_HDR + 1] = state;
        bytes[NLMSG_HDR + DIAG_MSG_SPORT..NLMSG_HDR + DIAG_MSG_SPORT + 2]
            .copy_from_slice(&1234u16.to_be_bytes());
        bytes[NLMSG_HDR + DIAG_MSG_SRC..NLMSG_HDR + DIAG_MSG_SRC + 16].copy_from_slice(&src);
        bytes[NLMSG_HDR + DIAG_MSG_DST..NLMSG_HDR + DIAG_MSG_DST + 16].copy_from_slice(&dst);
        bytes
    }

    fn compat_done(status: i32) -> Vec<u8> {
        let mut bytes = vec![0; NLMSG_HDR + 4];
        bytes[0..4].copy_from_slice(&((NLMSG_HDR + 4) as u32).to_ne_bytes());
        bytes[4..6].copy_from_slice(&NLMSG_DONE.to_ne_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_ne_bytes());
        bytes[NLMSG_HDR..].copy_from_slice(&status.to_ne_bytes());
        bytes
    }

    #[test]
    fn compat_request_and_mixed_family_record_parity() {
        let (req, len, kind) = tcp_request(DumpRequest::Both);
        assert_eq!(
            (
                len,
                kind,
                u32_at(&req, 0),
                u16_at(&req, 4),
                req[16],
                req[19],
                u32_at(&req, 68)
            ),
            (76, 18, Some(76), Some(18), 0, 2, Some(u32::MAX))
        );
        let (req, len, kind) = tcp_request(DumpRequest::Family(libc::AF_INET6 as u8));
        assert_eq!(
            (
                len,
                kind,
                u32_at(&req, 0),
                req[16],
                req[17],
                req[18],
                u32_at(&req, 20)
            ),
            (72, 20, Some(72), 10, 6, 2, Some(u32::MAX))
        );
        let mut v4 = [0; 16];
        v4[0] = 127;
        v4[3] = 1;
        let mut v6 = [0; 16];
        v6[15] = 1;
        let mut mapped = [0; 16];
        mapped[10] = 255;
        mapped[11] = 255;
        mapped[12] = 127;
        mapped[15] = 1;
        let mut v4_global = [0; 16];
        v4_global[0] = 192;
        let records = [
            compat_record(1, libc::AF_INET as u8, 1, v4, v4),
            compat_record(2, libc::AF_INET6 as u8, 1, v6, v6),
            compat_record(3, libc::AF_INET6 as u8, 1, mapped, mapped),
            compat_record(4, libc::AF_INET as u8, TCP_LISTEN, v4, [0; 16]),
            compat_record(5, libc::AF_INET as u8, 5, v4, v4_global),
            compat_record(0, libc::AF_INET as u8, 6, v4, v4),
        ];
        let mut combined = Vec::new();
        let mut old = Vec::new();
        for bytes in &records {
            assert!(!parse_replies_for(bytes, &mut combined, TCPDIAG_GETSOCK, true).unwrap());
            let mut per_family = bytes.clone();
            per_family[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
            assert!(!parse_replies(&per_family, &mut old).unwrap());
        }
        assert!(parse_replies_for(&compat_done(0), &mut combined, TCPDIAG_GETSOCK, true).unwrap());
        assert_eq!(combined, old);
        assert_eq!(combined.len(), 5);
        assert_eq!(
            combined.iter().map(|s| s.loopback).collect::<Vec<_>>(),
            [true, true, true, false, false]
        );
        assert_eq!(combined.iter().filter(|s| s.listening).count(), 1);
    }

    #[test]
    fn compat_short_tcp_info_preserves_missing_counter_zeros() {
        let mut bytes = compat_record(1, libc::AF_INET as u8, 1, [0; 16], [0; 16]);
        let len = NLMSG_HDR + DIAG_MSG_LEN + 4 + 128;
        bytes.truncate(len);
        bytes[0..4].copy_from_slice(&(len as u32).to_ne_bytes());
        bytes[NLMSG_HDR + DIAG_MSG_LEN..NLMSG_HDR + DIAG_MSG_LEN + 2]
            .copy_from_slice(&132u16.to_ne_bytes());
        let mut new = Vec::new();
        assert!(!parse_replies_for(&bytes, &mut new, TCPDIAG_GETSOCK, true).unwrap());
        assert_eq!((new[0].sent, new[0].received), (123, 0));
        bytes[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        let mut old = Vec::new();
        assert!(!parse_replies(&bytes, &mut old).unwrap());
        assert_eq!(new, old);
    }

    #[test]
    fn compat_requires_kernel_peer_and_bounded_completion() {
        let mut peer: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        peer.nl_family = libc::AF_NETLINK as _;
        let len = std::mem::size_of_val(&peer) as libc::socklen_t;
        assert!(kernel_peer(&peer, len));
        assert!(!kernel_peer(&peer, len - 1));
        peer.nl_pid = 4;
        assert!(!kernel_peer(&peer, len));
        peer.nl_pid = 0;
        peer.nl_groups = 1;
        assert!(!kernel_peer(&peer, len));
        peer.nl_groups = 0;
        peer.nl_family = libc::AF_UNIX as _;
        assert!(!kernel_peer(&peer, len));
        // Expired overall deadline cannot enter a blocking receive even with no socket.
        assert_eq!(
            recv_compat(-1, &mut [0; 32], Instant::now())
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn compat_rejects_malformed_error_and_interrupted_dumps() {
        let good = compat_record(1, libc::AF_INET as u8, 1, [0; 16], [0; 16]);
        let mut invalid = Vec::new();
        invalid.push(compat_done(-5));
        let mut interrupted = compat_done(0);
        interrupted[6..8].copy_from_slice(&(libc::NLM_F_DUMP_INTR as u16).to_ne_bytes());
        invalid.push(interrupted);
        let mut wrong_seq = compat_done(0);
        wrong_seq[8..12].copy_from_slice(&2u32.to_ne_bytes());
        invalid.push(wrong_seq);
        let mut err = compat_done(-95);
        err[4..6].copy_from_slice(&NLMSG_ERROR.to_ne_bytes());
        invalid.push(err);
        let mut short = good.clone();
        short.pop();
        invalid.push(short);
        let mut bad_attr = good.clone();
        bad_attr[NLMSG_HDR + DIAG_MSG_LEN..NLMSG_HDR + DIAG_MSG_LEN + 2]
            .copy_from_slice(&3u16.to_ne_bytes());
        invalid.push(bad_attr);
        let mut wrong_kind = good.clone();
        wrong_kind[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        invalid.push(wrong_kind);
        for bytes in invalid {
            let mut rows = Vec::new();
            assert!(!parse_replies_for(&good, &mut rows, TCPDIAG_GETSOCK, true).unwrap());
            assert!(parse_replies_for(&bytes, &mut rows, TCPDIAG_GETSOCK, true).is_err());
        }
    }

    #[test]
    fn compat_fallback_discards_partial_records_and_retries_after_cooldown() {
        let row = |inode| TcpSocket {
            inode,
            uid: 1000,
            sent: 123,
            received: 456,
            loopback: true,
            listening: false,
            local_port: 42,
        };
        let now = Instant::now();
        let mut retry = None;
        let mut out = vec![row(10)];
        let mut calls = vec![];
        dump_snapshot_with(now, &mut retry, &mut out, |request, rows| {
            calls.push(request);
            match request {
                DumpRequest::Both => {
                    rows.push(row(99));
                    Err(io::ErrorKind::InvalidData.into())
                }
                DumpRequest::Family(family) => {
                    rows.push(row(family.into()));
                    Ok(())
                }
            }
        })
        .unwrap();
        assert_eq!(out, [row(10), row(2), row(10)]);
        assert_eq!(
            calls,
            [
                DumpRequest::Both,
                DumpRequest::Family(2),
                DumpRequest::Family(10)
            ]
        );
        assert_eq!(retry, Some(now + COMPAT_RETRY));
        out.clear();
        dump_snapshot_with(
            now + Duration::from_secs(1),
            &mut retry,
            &mut out,
            |request, rows| match request {
                DumpRequest::Both => panic!("compat retry flooded"),
                DumpRequest::Family(2) => {
                    rows.push(row(2));
                    Ok(())
                }
                DumpRequest::Family(_) => Err(io::ErrorKind::PermissionDenied.into()),
            },
        )
        .unwrap_err();
        assert!(out.is_empty());
        dump_snapshot_with(now + COMPAT_RETRY, &mut retry, &mut out, |request, rows| {
            assert_eq!(request, DumpRequest::Both);
            rows.push(row(1));
            Ok(())
        })
        .unwrap();
        assert_eq!(out, [row(1)]);
        assert_eq!(retry, None);
    }

    #[test]
    fn compat_duplicate_inode_falls_back_without_double_counting() {
        let row = |inode| TcpSocket {
            inode,
            uid: 1000,
            sent: 123,
            received: 456,
            loopback: true,
            listening: false,
            local_port: 42,
        };
        let mut rows = Vec::new();
        let mut retry = None;
        dump_snapshot_with(Instant::now(), &mut retry, &mut rows, |kind, rows| {
            match kind {
                DumpRequest::Both => {
                    rows.extend([row(3), row(3)]);
                }
                DumpRequest::Family(family) => rows.push(row(family.into())),
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(rows, [row(2), row(10)]);
        assert!(retry.is_some());
    }

    /// End to end against the running kernel: traffic over a loopback TCP connection is counted
    /// once, for the client side (the accepting side is excluded).
    #[test]
    fn measures_own_loopback_traffic() {
        let _fixture_guard = LIVE_SOCKET_TEST_LOCK
            .lock()
            .expect("live socket fixture lock poisoned");
        let pid = std::process::id();
        let mut processes = HashMap::new();
        processes.insert(
            pid,
            Process {
                pid,
                ..Default::default()
            },
        );

        let mut traffic = SocketTraffic::default();
        if !traffic.sample(&mut processes) {
            eprintln!("sock_diag unavailable here; skipping");
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let payload = vec![7u8; 256 * 1024];
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; payload.len()];
            server.read_exact(&mut buf).unwrap();
            buf.len()
        });
        client.write_all(&vec![7u8; 256 * 1024]).unwrap();
        assert_eq!(reader.join().unwrap(), 256 * 1024);
        std::thread::sleep(std::time::Duration::from_millis(50));

        assert!(traffic.sample(&mut processes));
        let rate = processes[&pid].usage_stats.network_usage;
        assert!(rate > 0., "loopback traffic not attributed: {rate}");
    }

    #[test]
    fn retries_tcp_owner_after_process_inventory_arrives() {
        let _fixture_guard = LIVE_SOCKET_TEST_LOCK
            .lock()
            .expect("live socket fixture lock poisoned");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let mut traffic = SocketTraffic::default();
        let mut processes = HashMap::new();
        if !traffic.sample(&mut processes) {
            return;
        }
        client.write_all(&[1; 8192]).unwrap();
        server.read_exact(&mut [0; 8192]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(traffic.sample(&mut processes));
        assert!(
            !traffic.unowned.is_empty(),
            "the absent process is the negative control"
        );
        let expired = Instant::now() - Duration::from_secs(3);
        for since in traffic.unowned.values_mut() {
            *since = expired;
        }
        let pid = std::process::id();
        processes.insert(
            pid,
            Process {
                pid,
                ..Default::default()
            },
        );
        client.write_all(&[1; 8192]).unwrap();
        server.read_exact(&mut [0; 8192]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(traffic.sample(&mut processes));
        assert!(processes[&pid].usage_stats.network_usage > 0.);
    }

    #[test]
    fn compat_live_dual_family_socket_parity() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::fs::MetadataExt;

        let _fixture_guard = LIVE_SOCKET_TEST_LOCK
            .lock()
            .expect("live socket fixture lock poisoned");

        let ordinary =
            std::env::var_os("TM_REQUIRE_SOCK_DIAG_NONLOOPBACK").is_some_and(|v| v == "1");
        let require_ipv6 =
            ordinary || std::env::var_os("TM_REQUIRE_SOCK_DIAG_IPV6").is_some_and(|v| v == "1");
        if ordinary {
            // Hosted gate creates a private network namespace and drops all
            // privileges before executing this test binary.
            assert_ne!(
                unsafe { libc::geteuid() },
                0,
                "ordinary-address gate must run unprivileged"
            );
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            assert!(status
                .lines()
                .find_map(|line| line.strip_prefix("CapEff:"))
                .is_some_and(|caps| caps.trim().bytes().all(|byte| byte == b'0')));
            assert!(status
                .lines()
                .find_map(|line| line.strip_prefix("NoNewPrivs:"))
                .is_some_and(|value| value.trim() == "1"));
        }
        fn inode(fd: &impl AsRawFd) -> u64 {
            std::fs::metadata(format!("/proc/self/fd/{}", fd.as_raw_fd()))
                .unwrap()
                .ino()
        }
        fn per_family() -> io::Result<Vec<TcpSocket>> {
            let mut rows = Vec::new();
            for family in [libc::AF_INET as u8, libc::AF_INET6 as u8] {
                dump_tcp(DumpRequest::Family(family), &mut rows)?;
            }
            Ok(rows)
        }
        fn combined() -> io::Result<Vec<TcpSocket>> {
            let mut rows = Vec::new();
            dump_tcp(DumpRequest::Both, &mut rows)?;
            Ok(rows)
        }
        if let Err(error) = per_family() {
            assert!(
                !require_ipv6,
                "required sock_diag kernel API unavailable: {error}"
            );
            eprintln!("sock_diag unavailable; live parity not qualified");
            return;
        }
        if let Err(error) = combined() {
            let unsupported = error.raw_os_error().is_some_and(|code| {
                matches!(
                    code,
                    libc::EOPNOTSUPP
                        | libc::ENOSYS
                        | libc::EINVAL
                        | libc::ENOENT
                        | libc::EPROTONOSUPPORT
                        | libc::EAFNOSUPPORT
                )
            });
            assert!(
                !require_ipv6 && unsupported,
                "compat sock_diag kernel API error: {error}"
            );
            eprintln!("compat sock_diag unsupported; fallback path remains active");
            return;
        }
        struct Fixture {
            listener: TcpListener,
            client: TcpStream,
            server: TcpStream,
            wanted: [u64; 3],
            loopback: bool,
        }
        fn compare_held(fixtures: &[Fixture], moved: bool) {
            // Bracket candidate by both baseline dumps. A delayed ACK/FIN can move
            // counters between calls, but must never reverse or lose bytes.
            let before = per_family().unwrap();
            let combined = combined().unwrap();
            let after = per_family().unwrap();
            for fixture in fixtures {
                for (i, inode) in fixture.wanted.into_iter().enumerate() {
                    let find = |rows: &[TcpSocket]| {
                        rows.iter()
                            .filter(|row| row.inode == inode)
                            .copied()
                            .collect::<Vec<_>>()
                    };
                    let a = find(&before);
                    let b = find(&combined);
                    let c = find(&after);
                    assert_eq!((a.len(), b.len(), c.len()), (1, 1, 1));
                    let a = a[0];
                    let b = b[0];
                    let c = c[0];
                    assert_eq!(
                        (a.uid, a.loopback, a.listening, a.local_port),
                        (b.uid, b.loopback, b.listening, b.local_port)
                    );
                    assert_eq!(
                        (c.uid, c.loopback, c.listening, c.local_port),
                        (b.uid, b.loopback, b.listening, b.local_port)
                    );
                    assert_eq!(b.uid, unsafe { libc::getuid() });
                    assert_eq!(b.listening, i == 0);
                    assert_eq!(b.loopback, fixture.loopback && i != 0);
                    assert!(a.sent <= b.sent && b.sent <= c.sent);
                    assert!(a.received <= b.received && b.received <= c.received);
                    if moved && i != 0 {
                        assert!(b.sent >= 8192 && b.received >= 8192);
                    }
                }
            }
        }
        fn held_pair(
            listener: TcpListener,
            client: TcpStream,
            mapped: bool,
            loopback: bool,
        ) -> Fixture {
            let (server, peer) = listener.accept().unwrap();
            if mapped {
                assert!(matches!(peer.ip(), IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some()));
            }
            if !loopback {
                assert_eq!(peer, client.local_addr().unwrap());
                assert!(!peer.ip().is_loopback());
                assert!(!listener.local_addr().unwrap().ip().is_loopback());
                assert_ne!(
                    client.local_addr().unwrap().ip(),
                    client.peer_addr().unwrap().ip()
                );
            }
            let wanted = [inode(&listener), inode(&client), inode(&server)];
            Fixture {
                listener,
                client,
                server,
                wanted,
                loopback,
            }
        }
        fn pair(
            listener: TcpListener,
            host: IpAddr,
            mapped: bool,
            source_port: Option<u16>,
        ) -> Fixture {
            let destination = SocketAddr::new(host, listener.local_addr().unwrap().port());
            let client = match source_port {
                Some(port) => bound_client(SocketAddr::new(host, port), destination),
                None => TcpStream::connect(destination).unwrap(),
            };
            held_pair(listener, client, mapped, true)
        }
        fn with_sockaddr(
            addr: SocketAddr,
            call: impl FnOnce(*const libc::sockaddr, libc::socklen_t) -> libc::c_int,
        ) -> libc::c_int {
            match addr {
                SocketAddr::V4(addr) => {
                    let raw = libc::sockaddr_in {
                        sin_family: libc::AF_INET as _,
                        sin_port: addr.port().to_be(),
                        sin_addr: libc::in_addr {
                            s_addr: u32::from_ne_bytes(addr.ip().octets()),
                        },
                        sin_zero: [0; 8],
                    };
                    call(
                        (&raw as *const libc::sockaddr_in).cast(),
                        std::mem::size_of_val(&raw) as _,
                    )
                }
                SocketAddr::V6(addr) => {
                    let raw = libc::sockaddr_in6 {
                        sin6_family: libc::AF_INET6 as _,
                        sin6_port: addr.port().to_be(),
                        sin6_flowinfo: 0,
                        sin6_addr: libc::in6_addr {
                            s6_addr: addr.ip().octets(),
                        },
                        sin6_scope_id: addr.scope_id(),
                    };
                    call(
                        (&raw as *const libc::sockaddr_in6).cast(),
                        std::mem::size_of_val(&raw) as _,
                    )
                }
            }
        }
        fn bound_client(source: SocketAddr, destination: SocketAddr) -> TcpStream {
            let family = if destination.is_ipv4() {
                libc::AF_INET
            } else {
                libc::AF_INET6
            };
            // SAFETY: descriptors are owned; sockaddr pointers refer to initialized
            // stack values that live throughout each synchronous syscall.
            unsafe {
                let fd = libc::socket(family, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
                assert!(fd >= 0, "TCP socket failed: {}", io::Error::last_os_error());
                let fd = OwnedFd::from_raw_fd(fd);
                let bound =
                    with_sockaddr(source, |addr, len| libc::bind(fd.as_raw_fd(), addr, len));
                assert_eq!(
                    bound,
                    0,
                    "required client source is not configured in the private CI namespace: {}",
                    io::Error::last_os_error()
                );
                let connected = with_sockaddr(destination, |addr, len| {
                    libc::connect(fd.as_raw_fd(), addr, len)
                });
                assert_eq!(
                    connected,
                    0,
                    "local connect failed: {}",
                    io::Error::last_os_error()
                );
                TcpStream::from(fd)
            }
        }
        fn ordinary_pair(
            server: IpAddr,
            source: IpAddr,
            listener_port: u16,
            client_port: u16,
        ) -> Fixture {
            assert!(!server.is_loopback() && !source.is_loopback() && server != source);
            let listener = TcpListener::bind((server, listener_port)).expect(
                "required ordinary listener address is not configured in the private CI namespace",
            );
            let destination = listener.local_addr().unwrap();
            let client = bound_client(SocketAddr::new(source, client_port), destination);
            assert_eq!(
                client.local_addr().unwrap(),
                SocketAddr::new(source, client_port)
            );
            assert_eq!(client.peer_addr().unwrap(), destination);
            held_pair(listener, client, false, false)
        }
        fn mapped_listener(port: u16) -> io::Result<TcpListener> {
            // Explicitly disable IPV6_V6ONLY before bind, independent of host defaults.
            // SAFETY: all syscalls use a descriptor owned by this scope and initialized args.
            unsafe {
                let fd = libc::socket(libc::AF_INET6, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(fd);
                let only: libc::c_int = 0;
                if libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::IPPROTO_IPV6,
                    libc::IPV6_V6ONLY,
                    (&only as *const libc::c_int).cast(),
                    std::mem::size_of_val(&only) as _,
                ) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                let mut addr: libc::sockaddr_in6 = std::mem::zeroed();
                addr.sin6_family = libc::AF_INET6 as _;
                addr.sin6_port = port.to_be();
                if libc::bind(
                    fd.as_raw_fd(),
                    (&addr as *const libc::sockaddr_in6).cast(),
                    std::mem::size_of_val(&addr) as _,
                ) < 0
                    || libc::listen(fd.as_raw_fd(), 1) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(TcpListener::from(fd))
            }
        }
        // A private namespace has no other listeners. Assign disjoint fixed
        // source/listener ports there so the historical loopback port heuristic
        // cannot be accidentally activated by an ephemeral-port collision.
        let listener_port = |index: u16| if ordinary { 19_000 + index } else { 0 };
        let client_port = |index: u16| ordinary.then_some(20_000 + index);
        let mut fixtures = vec![pair(
            TcpListener::bind((Ipv4Addr::LOCALHOST, listener_port(1))).unwrap(),
            Ipv4Addr::LOCALHOST.into(),
            false,
            client_port(1),
        )];
        match TcpListener::bind((Ipv6Addr::LOCALHOST, listener_port(2))) {
            Ok(listener) => fixtures.push(pair(
                listener,
                Ipv6Addr::LOCALHOST.into(),
                false,
                client_port(2),
            )),
            Err(error) => {
                assert!(!require_ipv6, "required IPv6 loopback unavailable: {error}");
                eprintln!("IPv6 unavailable; live IPv6 parity not qualified");
            }
        }
        match mapped_listener(listener_port(3)) {
            Ok(listener) => fixtures.push(pair(
                listener,
                Ipv4Addr::LOCALHOST.into(),
                true,
                client_port(3),
            )),
            Err(error) => {
                assert!(
                    !require_ipv6,
                    "required IPv4-mapped IPv6 loopback unavailable: {error}"
                );
                eprintln!("IPv4-mapped IPv6 unavailable; mapped live parity not qualified");
            }
        }
        if ordinary {
            // Distinct non-loopback source/destination addresses supplied by the
            // isolated hosted gate. These are local-only routes, never internet traffic.
            fixtures.push(ordinary_pair(
                "192.0.2.1".parse().unwrap(),
                "192.0.2.2".parse().unwrap(),
                listener_port(4),
                client_port(4).unwrap(),
            ));
            fixtures.push(ordinary_pair(
                "fd00:746d::1".parse().unwrap(),
                "fd00:746d::2".parse().unwrap(),
                listener_port(5),
                client_port(5).unwrap(),
            ));
            assert_eq!(
                fixtures.len(),
                5,
                "all three loopback and both ordinary fixtures are mandatory"
            );
        }
        // All enabled families are held simultaneously in every dump.
        compare_held(&fixtures, false);
        let pid = std::process::id();
        let mut old_processes = HashMap::from([(
            pid,
            Process {
                pid,
                ..Default::default()
            },
        )]);
        let mut new_processes = old_processes.clone();
        // Force the oracle through the original two-family path for longer
        // than the hosted gate's entire timeout, including its kill grace.
        let mut old_traffic = SocketTraffic {
            compat_retry_at: Some(Instant::now() + Duration::from_secs(60)),
            ..Default::default()
        };
        let mut new_traffic = SocketTraffic::default();
        assert!(old_traffic.sample(&mut old_processes));
        assert!(new_traffic.sample(&mut new_processes));
        assert!(
            new_traffic.compat_retry_at.is_none(),
            "initial compat path silently fell back"
        );
        for fixture in &fixtures {
            for inode in fixture.wanted {
                assert!(old_traffic.last.contains_key(&inode));
                assert_eq!(old_traffic.last.get(&inode), new_traffic.last.get(&inode));
            }
        }
        let old_time = old_traffic.last_time.unwrap();
        let new_time = new_traffic.last_time.unwrap();
        for f in &mut fixtures {
            f.client.write_all(&[5; 8192]).unwrap();
            f.server.read_exact(&mut [0; 8192]).unwrap();
            f.server.write_all(&[7; 8192]).unwrap();
            f.client.read_exact(&mut [0; 8192]).unwrap();
        }
        // Data arriving in the reader does not establish that the TCP sender
        // has already received its ACK. Wait for the actual kernel byte counters
        // of both held endpoints instead of relying on scheduler timing.
        let ack_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let rows = per_family().unwrap();
            let ready = fixtures.iter().all(|fixture| {
                fixture.wanted[1..].iter().all(|inode| {
                    let (sent, received) = old_traffic.last[inode];
                    rows.iter()
                        .find(|row| row.inode == *inode)
                        .is_some_and(|row| {
                            row.sent.saturating_sub(sent) >= 8192
                                && row.received.saturating_sub(received) >= 8192
                        })
                })
            });
            if ready {
                break;
            }
            assert!(
                Instant::now() < ack_deadline,
                "controlled traffic did not reach expected TCP counters before deadline"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        compare_held(&fixtures, true);
        assert!(old_traffic.sample(&mut old_processes));
        assert!(new_traffic.sample(&mut new_processes));
        assert!(
            old_traffic.compat_retry_at.is_some(),
            "old oracle did not stay on per-family path"
        );
        assert!(
            new_traffic.compat_retry_at.is_none(),
            "compat path silently fell back"
        );
        let moved_old = (old_processes[&pid].usage_stats.network_usage
            * old_traffic
                .last_time
                .unwrap()
                .duration_since(old_time)
                .as_secs_f32())
        .round() as u64;
        let moved_new = (new_processes[&pid].usage_stats.network_usage
            * new_traffic
                .last_time
                .unwrap()
                .duration_since(new_time)
                .as_secs_f32())
        .round() as u64;
        // Loopback proxy suppression counts one endpoint; ordinary TCP counts
        // both independent endpoints even when owned by the same test process.
        let expected: u64 = fixtures
            .iter()
            .map(|f| if f.loopback { 16_384 } else { 32_768 })
            .sum();
        if ordinary {
            assert_eq!(expected, 114_688);
        }
        assert_eq!(moved_old, expected);
        assert_eq!(moved_new, moved_old);
        for f in &fixtures {
            assert_eq!(new_traffic.owners.get(&f.wanted[1]), Some(&pid));
            assert_eq!(old_traffic.owners.get(&f.wanted[1]), Some(&pid));
            let expected_server = (!f.loopback).then_some(&pid);
            assert_eq!(new_traffic.owners.get(&f.wanted[2]), expected_server);
            assert_eq!(old_traffic.owners.get(&f.wanted[2]), expected_server);
            f.client.shutdown(Shutdown::Write).unwrap();
        }
        // Observe delivery of the half-close rather than sleeping a fixed time.
        for fixture in &mut fixtures {
            fixture
                .server
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            assert_eq!(fixture.server.read(&mut [0; 1]).unwrap(), 0);
        }
        compare_held(&fixtures, true);
        let closed: HashSet<_> = fixtures.iter().flat_map(|f| f.wanted).collect();
        for f in fixtures {
            drop((f.listener, f.client, f.server));
        }
        let close_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let old = per_family().unwrap();
            let new = combined().unwrap();
            if [&old, &new]
                .into_iter()
                .all(|rows| !rows.iter().any(|row| closed.contains(&row.inode)))
            {
                break;
            }
            assert!(
                Instant::now() < close_deadline,
                "closed fixture inode remained in the TCP dump"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        if ordinary {
            eprintln!("qualified native IPv4/IPv6 and mapped proxy loopback plus ordinary IPv4/IPv6: {expected} exact per-PID bytes, no fallback");
        }
    }

    #[test]
    fn loopback_addresses() {
        let v4 = |a: [u8; 4]| {
            let mut b = [0u8; 16];
            b[..4].copy_from_slice(&a);
            b
        };
        assert!(is_loopback(libc::AF_INET as u8, &v4([127, 0, 0, 1])));
        assert!(!is_loopback(libc::AF_INET as u8, &v4([192, 168, 1, 2])));
        let mut v6 = [0u8; 16];
        v6[15] = 1;
        assert!(is_loopback(libc::AF_INET6 as u8, &v6));
        let mut mapped = [0u8; 16];
        mapped[10] = 0xff;
        mapped[11] = 0xff;
        mapped[12] = 127;
        mapped[15] = 1;
        assert!(is_loopback(libc::AF_INET6 as u8, &mapped));
        let mut global = [0u8; 16];
        global[0] = 0x20;
        assert!(!is_loopback(libc::AF_INET6 as u8, &global));
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Prints the busiest processes of this machine and the sampling cost (manual check).
    #[test]
    #[ignore]
    fn live_top_processes() {
        let mut processes: HashMap<u32, Process> = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .map(|pid| {
                let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                (
                    pid,
                    Process {
                        pid,
                        name: name.trim().into(),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let mut traffic = SocketTraffic::default();
        assert!(traffic.sample(&mut processes));
        for round in 0..3 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let started = Instant::now();
            traffic.sample(&mut processes);
            let cost = started.elapsed();
            let mut top: Vec<_> = processes
                .values()
                .filter(|p| p.usage_stats.network_usage > 0.)
                .collect();
            top.sort_by(|a, b| {
                b.usage_stats
                    .network_usage
                    .total_cmp(&a.usage_stats.network_usage)
            });
            println!("round {round}: sample took {cost:?}");
            for p in top.iter().take(6) {
                println!(
                    "  {:>8} {:<20} {:>10.0} B/s",
                    p.pid, p.name, p.usage_stats.network_usage
                );
            }
        }
    }
}

#[cfg(test)]
mod profile {
    use super::*;

    #[test]
    #[ignore]
    fn profile_parts() {
        let mut cache = FdCache::default();
        for _ in 0..3 {
            let t = Instant::now();
            let mut sockets = vec![];
            dump_tcp(DumpRequest::Family(libc::AF_INET as u8), &mut sockets).unwrap();
            dump_tcp(DumpRequest::Family(libc::AF_INET6 as u8), &mut sockets).unwrap();
            let dump = t.elapsed();
            let t = Instant::now();
            let wanted: HashSet<u64> = sockets.iter().map(|s| s.inode).collect();
            let pids: Vec<u32> = std::fs::read_dir("/proc")
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect();
            let mut owners = HashMap::new();
            cache.find_owners(pids.iter().copied(), &wanted, &mut owners);
            println!(
                "{} sockets, dump {dump:?}; owners {} of {}, scan {:?}",
                sockets.len(),
                owners.len(),
                wanted.len(),
                t.elapsed()
            );
        }
    }
}
