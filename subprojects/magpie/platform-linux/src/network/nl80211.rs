//! Read the same station attributes as `iw link` via Linux generic netlink.
//! No scans, subscriptions or privileged operations. Missing driver data is
//! normal, including a driver reporting only one direction.

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

// Stable UAPI from linux/nl80211.h.
const CMD_GET_INTERFACE: u8 = 5;
const CMD_GET_STATION: u8 = 17;
const ATTR_IFINDEX: u16 = 3;
const ATTR_IFTYPE: u16 = 5;
const ATTR_STA_INFO: u16 = 21;
const ATTR_WIPHY_FREQ: u16 = 38;
const IFTYPE_STATION: u32 = 2;
const IFTYPE_P2P_CLIENT: u32 = 8;
const STA_INFO_TX_BITRATE: u16 = 8;
const STA_INFO_RX_BITRATE: u16 = 14;
const RATE_INFO_BITRATE: u16 = 1;
const RATE_INFO_BITRATE32: u16 = 5;

#[derive(Default)]
pub(super) struct Link {
    pub frequency_mhz: Option<u32>,
    pub rx_kbps: Option<u32>,
    pub tx_kbps: Option<u32>,
}

pub(super) fn link(name: &str) -> Option<Link> {
    let name = CString::new(name).ok()?;
    // SAFETY: name is NUL terminated and remains live through the call.
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return None;
    }
    let mut socket = Socket::open()?;
    let control = socket.request(
        libc::GENL_ID_CTRL as u16,
        libc::CTRL_CMD_GETFAMILY as u8,
        libc::CTRL_ATTR_FAMILY_NAME as u16,
        b"nl80211\0",
    )?;
    let family = u16::from_ne_bytes(
        attr(control, libc::CTRL_ATTR_FAMILY_ID as u16)?
            .try_into()
            .ok()?,
    );
    let iface = socket.request(
        family,
        CMD_GET_INTERFACE,
        ATTR_IFINDEX,
        &index.to_ne_bytes(),
    )?;
    let frequency_mhz = number(iface, ATTR_WIPHY_FREQ).filter(|v| *v != 0);
    let mut link = Link {
        frequency_mhz,
        ..Default::default()
    };
    // An AP's list of clients is not a single negotiated link.
    if !matches!(
        number(iface, ATTR_IFTYPE),
        Some(IFTYPE_STATION | IFTYPE_P2P_CLIENT)
    ) {
        return Some(link);
    }
    if let Some(info) = socket
        .request(family, CMD_GET_STATION, ATTR_IFINDEX, &index.to_ne_bytes())
        .and_then(|station| attr(station, ATTR_STA_INFO))
    {
        link.rx_kbps = bitrate(info, STA_INFO_RX_BITRATE);
        link.tx_kbps = bitrate(info, STA_INFO_TX_BITRATE);
    }
    Some(link)
}

fn bitrate(info: &[u8], direction: u16) -> Option<u32> {
    let rate = attr(info, direction)?;
    // Both encodings count 100 kbit/s units. The 16-bit field cannot cover
    // high Wi-Fi 7 rates and may be absent entirely.
    let units = number(rate, RATE_INFO_BITRATE32).or_else(|| {
        let short = attr(rate, RATE_INFO_BITRATE)?.try_into().ok()?;
        Some(u32::from(u16::from_ne_bytes(short)))
    })?;
    units.checked_mul(100).filter(|value| *value != 0)
}

fn number(attrs: &[u8], kind: u16) -> Option<u32> {
    Some(u32::from_ne_bytes(attr(attrs, kind)?.try_into().ok()?))
}

fn attr(mut attrs: &[u8], kind: u16) -> Option<&[u8]> {
    while let [a, b, c, d, ..] = *attrs {
        let len = usize::from(u16::from_ne_bytes([a, b]));
        let payload = attrs.get(4..len)?;
        if u16::from_ne_bytes([c, d]) & libc::NLA_TYPE_MASK as u16 == kind {
            return Some(payload);
        }
        attrs = attrs.get(len.next_multiple_of(4)..)?;
    }
    None
}

struct Socket {
    fd: OwnedFd,
    buffer: Vec<u8>,
}

impl Socket {
    fn open() -> Option<Self> {
        // Synchronous generic netlink handlers queue their reply during send.
        // Nonblocking reads also bound the failure path if a reply is lost.
        // SAFETY: a successful socket call returns a fresh owned descriptor.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                libc::NETLINK_GENERIC,
            )
        };
        if fd < 0 {
            return None;
        }
        Some(Self {
            // SAFETY: fd was checked above and ownership is transferred once.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            buffer: vec![0; 16 * 1024],
        })
    }

    /// Each request has one aligned attribute. The station dump is last on
    /// this private socket; reject ambiguous peers instead of picking a rate
    /// from a different station (e.g. a direct link peer).
    fn request(&mut self, family: u16, cmd: u8, key: u16, value: &[u8]) -> Option<&[u8]> {
        let dump = cmd == CMD_GET_STATION;
        let flags = libc::NLM_F_REQUEST | if dump { libc::NLM_F_DUMP } else { 0 };
        let mut req = [0u8; 32]; // nlmsghdr + genlmsghdr + nlattr + up to 8 bytes
        let len = 24 + value.len();
        req[..4].copy_from_slice(&(len as u32).to_ne_bytes());
        req[4..6].copy_from_slice(&family.to_ne_bytes());
        req[6..8].copy_from_slice(&(flags as u16).to_ne_bytes());
        req[8..12].copy_from_slice(&u32::from(cmd).to_ne_bytes()); // unique sequence
        req[16] = cmd;
        req[17] = 1;
        req[20..22].copy_from_slice(&((4 + value.len()) as u16).to_ne_bytes());
        req[22..24].copy_from_slice(&key.to_ne_bytes());
        req.get_mut(24..len)?.copy_from_slice(value);
        let fd = self.fd.as_raw_fd();
        // SAFETY: send reads len initialized bytes. Netlink defaults to the kernel.
        if unsafe { libc::send(fd, req.as_ptr().cast(), len, 0) } != len as isize {
            return None;
        }
        let mut used = 0;
        let mut reply = None;
        loop {
            let buf = self.buffer.get_mut(used..)?;
            // SAFETY: recvfrom writes within buf and the supplied sockaddr_nl.
            let mut sender: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
            let mut size = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
            let n = unsafe {
                libc::recvfrom(
                    fd,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_TRUNC,
                    (&mut sender as *mut libc::sockaddr_nl).cast(),
                    &mut size,
                )
            };
            if n <= 0 || n as usize > buf.len() || sender.nl_pid != 0 {
                return None;
            }
            let end = used + n as usize;
            while used < end {
                let msg = self.buffer.get(used..end)?;
                let len = u32::from_ne_bytes(msg.get(..4)?.try_into().ok()?) as usize;
                let msg = msg.get(..len)?;
                let kind = u16::from_ne_bytes(msg.get(4..6)?.try_into().ok()?);
                let flags = u16::from_ne_bytes(msg.get(6..8)?.try_into().ok()?);
                if msg.get(8..12)? != &req[8..12] || flags & libc::NLM_F_DUMP_INTR as u16 != 0 {
                    return None;
                }
                if kind == libc::NLMSG_DONE as u16 {
                    if msg.get(16..20)? != [0; 4] {
                        return None;
                    }
                    return self.buffer.get(reply?);
                }
                if kind != family || len < 20 || reply.is_some() {
                    return None;
                }
                reply = Some(used + 20..used + len);
                if !dump {
                    return self.buffer.get(reply?);
                }
                used += len.next_multiple_of(4);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nla(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = ((4 + data.len()) as u16).to_ne_bytes().to_vec();
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(data);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    #[test]
    fn station_rates_are_independent_and_prefer_bitrate32() {
        let short = nla(RATE_INFO_BITRATE, &19215u16.to_ne_bytes());
        let mut info = nla(STA_INFO_TX_BITRATE | 0x8000, &short);
        assert_eq!(bitrate(&info, STA_INFO_TX_BITRATE), Some(1_921_500));
        assert_eq!(bitrate(&info, STA_INFO_RX_BITRATE), None);
        let long = nla(RATE_INFO_BITRATE32, &86472u32.to_ne_bytes());
        info.extend(nla(STA_INFO_RX_BITRATE, &[short, long].concat()));
        assert_eq!(bitrate(&info, STA_INFO_RX_BITRATE), Some(8_647_200));
        assert_eq!(bitrate(&info, STA_INFO_TX_BITRATE), Some(1_921_500));
    }

    #[test]
    fn invalid_or_missing_rates_are_unknown() {
        for units in [0, u32::MAX] {
            let rate = nla(RATE_INFO_BITRATE32, &units.to_ne_bytes());
            assert_eq!(
                bitrate(&nla(STA_INFO_RX_BITRATE, &rate), STA_INFO_RX_BITRATE),
                None
            );
        }
        for data in [&[][..], &[0, 0, 0, 0], &[8, 0, 14, 0, 1]] {
            assert_eq!(bitrate(data, STA_INFO_RX_BITRATE), None);
        }
    }
}
