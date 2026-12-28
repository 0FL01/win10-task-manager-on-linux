//! Read-only interface telemetry without NetworkManager. Kernel data is the
//! source of truth for counters, and missing metadata stays absent.
use std::collections::HashMap;
use std::ffi::CStr;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

use magpie_platform::network::{Connection, ConnectionKind, ConnectionState, NetworkSampler};

use super::{interface_iter::InterfaceIter, stats, util, TransferStats};

#[derive(Default)]
struct Addresses {
    ipv4: Vec<Ipv4Addr>,
    ipv6: Vec<Ipv6Addr>,
}

fn addresses() -> HashMap<String, Addresses> {
    let mut result = HashMap::<String, Addresses>::new();
    let mut list = std::ptr::null_mut();
    // SAFETY: libc owns the linked list until freeifaddrs. Every pointer is
    // checked and sockaddr casts are selected using sa_family.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return result;
        }
        let mut current = list;
        while let Some(entry) = current.as_ref() {
            if !entry.ifa_name.is_null() && !entry.ifa_addr.is_null() {
                let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
                let addr = &*entry.ifa_addr;
                match addr.sa_family as libc::c_int {
                    libc::AF_INET => {
                        let v = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                        let ip = Ipv4Addr::from(u32::from_be(v.sin_addr.s_addr));
                        if !ip.is_unspecified() {
                            result.entry(name.into_owned()).or_default().ipv4.push(ip);
                        }
                    }
                    libc::AF_INET6 => {
                        let v = &*entry.ifa_addr.cast::<libc::sockaddr_in6>();
                        let ip = Ipv6Addr::from(v.sin6_addr.s6_addr);
                        if !ip.is_unspecified() {
                            result.entry(name.into_owned()).or_default().ipv6.push(ip);
                        }
                    }
                    _ => {}
                }
            }
            current = entry.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    result
}

fn state(operstate: &str, has_address: bool) -> ConnectionState {
    match operstate {
        "up" => ConnectionState::Connected,
        "down" | "lowerlayerdown" => ConnectionState::Disconnected,
        "dormant" => ConnectionState::Connecting,
        "notpresent" => ConnectionState::Unavailable,
        "unknown" if has_address => ConnectionState::Connected,
        _ => ConnectionState::Unknown,
    }
}

fn merge_kernel_state(metadata: ConnectionState, kernel: ConnectionState) -> ConnectionState {
    // Preserve managed transitions but do not report an unplugged interface
    // as connected solely because the optional metadata is lagging.
    match (metadata, kernel) {
        (ConnectionState::Unknown, _) => kernel,
        (
            ConnectionState::Connected,
            ConnectionState::Disconnected | ConnectionState::Unavailable,
        ) => kernel,
        _ => metadata,
    }
}

fn first_ipv6(addresses: &Addresses) -> Option<Ipv6Addr> {
    addresses
        .ipv6
        .iter()
        .copied()
        .find(|a| !a.is_unicast_link_local())
        .or_else(|| addresses.ipv6.first().copied())
}

fn merge_metadata(kernel: &mut Connection, optional: &Connection, addresses: Option<&Addresses>) {
    // Ignore metadata from a deleted/recreated or renamed interface. Kernel
    // counters, MAC, and address membership are never supplied by NetworkManager.
    if kernel.hw_address.is_empty() || !kernel.hw_address.eq_ignore_ascii_case(&optional.hw_address)
    {
        return;
    }
    kernel.device_name.clone_from(&optional.device_name);
    kernel.kind = util::merge_connection_kind(kernel.kind(), optional.kind()) as i32;
    kernel.state = merge_kernel_state(optional.state(), kernel.state()) as i32;
    if kernel.kind == ConnectionKind::Wireless as i32
        && kernel.state() == ConnectionState::Connected
    {
        kernel
            .wireless_connection
            .clone_from(&optional.wireless_connection);
        if optional.max_speed_bytes_ps.is_some() {
            kernel.max_speed_bytes_ps = optional.max_speed_bytes_ps;
        }
    }
    if let Some(addresses) = addresses {
        if let Some(ip) = optional
            .ipv4_address
            .as_deref()
            .and_then(|a| a.parse::<Ipv4Addr>().ok())
        {
            if addresses.ipv4.contains(&ip) {
                kernel.ipv4_address = Some(ip.to_string());
            }
        }
        if let Some(ip) = optional
            .ipv6_address
            .as_deref()
            .and_then(|a| a.parse::<Ipv6Addr>().ok())
        {
            if addresses.ipv6.contains(&ip) {
                kernel.ipv6_address = Some(ip.to_string());
            }
        }
    }
}

#[derive(Default)]
pub struct Sampler {
    stats_cache: HashMap<String, TransferStats>,
    identities: HashMap<String, (String, String)>,
}

impl NetworkSampler for Sampler {
    fn sample(&mut self, metadata: &HashMap<String, Connection>) -> HashMap<String, Connection> {
        let addresses = addresses();
        let mut connections = HashMap::new();
        for iface in InterfaceIter::new().filter(|name| !name.starts_with("lo")) {
            let root = Path::new("/sys/class/net").join(&*iface);
            let identity = (
                std::fs::read_to_string(root.join("ifindex")).unwrap_or_default(),
                std::fs::read_to_string(root.join("address")).unwrap_or_default(),
            );
            if self.identities.get(&*iface) != Some(&identity) {
                self.stats_cache.remove(&*iface);
                self.identities.insert(iface.to_string(), identity);
            }
            if let Some(mut value) = connection(&iface, &addresses, &mut self.stats_cache) {
                if let Some(optional) = metadata.get(&*iface) {
                    merge_metadata(&mut value, optional, addresses.get(&*iface));
                }
                connections.insert(iface.into_owned(), value);
            }
        }
        self.stats_cache
            .retain(|name, _| connections.contains_key(name));
        self.identities
            .retain(|name, _| connections.contains_key(name));
        connections
    }
}

fn connection(
    iface: &str,
    addresses: &HashMap<String, Addresses>,
    cache: &mut HashMap<String, TransferStats>,
) -> Option<Connection> {
    let root = Path::new("/sys/class/net").join(iface);
    let read = |key| {
        std::fs::read_to_string(root.join(key))
            .ok()
            .map(|s| s.trim().to_owned())
    };
    let ip = addresses.get(iface);
    let has_address = ip.is_some_and(|a| !a.ipv4.is_empty() || !a.ipv6.is_empty());
    let (tx, rx) = stats::bytes_transfered(iface);
    // A vanished interface must not publish invented zero counters.
    let (tx, rx) = (tx?, rx?);
    let (tx_rate, rx_rate) = stats::transfer_rates(iface, cache, tx, rx);
    Some(Connection {
        id: iface.to_owned(),
        kind: util::connection_kind_from_name(iface) as i32,
        hw_address: read("address").unwrap_or_default(),
        state: state(
            read("operstate").as_deref().unwrap_or("unknown"),
            has_address,
        ) as i32,
        tx_total_bytes: tx,
        rx_total_bytes: rx,
        tx_rate_bytes_ps: tx_rate,
        rx_rate_bytes_ps: rx_rate,
        max_speed_bytes_ps: stats::max_speed(iface),
        ipv4_address: ip
            .and_then(|a| a.ipv4.first().copied())
            .map(|a| a.to_string()),
        ipv6_address: ip.and_then(first_ipv6).map(|a| a.to_string()),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_state_distinguishes_down_and_unknown() {
        assert_eq!(state("up", false), ConnectionState::Connected);
        assert_eq!(state("down", true), ConnectionState::Disconnected);
        assert_eq!(state("unknown", false), ConnectionState::Unknown);
        assert_eq!(state("unknown", true), ConnectionState::Connected);
    }

    #[test]
    fn unmanaged_link_uses_kernel_but_managed_transition_is_preserved() {
        assert_eq!(
            merge_kernel_state(ConnectionState::Unknown, ConnectionState::Connected),
            ConnectionState::Connected
        );
        assert_eq!(
            merge_kernel_state(ConnectionState::Connecting, ConnectionState::Connected),
            ConnectionState::Connecting
        );
        assert_eq!(
            merge_kernel_state(ConnectionState::Unknown, ConnectionState::Disconnected),
            ConnectionState::Disconnected
        );
    }

    #[test]
    fn optional_metadata_preserves_network_classification_contract() {
        for (kernel_kind, metadata_kind, expected) in [
            (
                ConnectionKind::Virtual,
                ConnectionKind::Other,
                ConnectionKind::Virtual,
            ),
            (
                ConnectionKind::Multipass,
                ConnectionKind::Other,
                ConnectionKind::Multipass,
            ),
            (
                ConnectionKind::Docker,
                ConnectionKind::Bridge,
                ConnectionKind::Docker,
            ),
            (
                ConnectionKind::Multipass,
                ConnectionKind::Bridge,
                ConnectionKind::Multipass,
            ),
            (
                ConnectionKind::Multipass,
                ConnectionKind::Virtual,
                ConnectionKind::Multipass,
            ),
            (
                ConnectionKind::Bridge,
                ConnectionKind::Other,
                ConnectionKind::Bridge,
            ),
            (
                ConnectionKind::Vpn,
                ConnectionKind::Other,
                ConnectionKind::Vpn,
            ),
            (
                ConnectionKind::Other,
                ConnectionKind::Virtual,
                ConnectionKind::Virtual,
            ),
            (
                ConnectionKind::Other,
                ConnectionKind::Wireless,
                ConnectionKind::Wireless,
            ),
            (
                ConnectionKind::Other,
                ConnectionKind::Wired,
                ConnectionKind::Wired,
            ),
            (
                ConnectionKind::Wireless,
                ConnectionKind::Wwan,
                ConnectionKind::Wwan,
            ),
        ] {
            let mut kernel = Connection {
                kind: kernel_kind as i32,
                hw_address: "01:02:03:04:05:06".into(),
                tx_total_bytes: 987,
                ..Default::default()
            };
            let mut metadata = Connection {
                kind: metadata_kind as i32,
                hw_address: "01:02:03:04:05:07".into(),
                ..Default::default()
            };
            // A stale identity cannot modify even otherwise meaningful metadata.
            merge_metadata(&mut kernel, &metadata, None);
            assert_eq!(kernel.kind(), kernel_kind);
            metadata.hw_address.clone_from(&kernel.hw_address);
            merge_metadata(&mut kernel, &metadata, None);
            assert_eq!(
                kernel.kind(),
                expected,
                "{kernel_kind:?} + {metadata_kind:?}"
            );
            assert_eq!(kernel.tx_total_bytes, 987);
        }
    }

    #[test]
    fn metadata_cannot_overwrite_counters_or_unassigned_addresses() {
        let addresses = Addresses {
            ipv4: vec!["192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap()],
            ipv6: vec!["2001:db8::1".parse().unwrap()],
        };
        let mut kernel = Connection {
            id: "eth-test".into(),
            hw_address: "01:02:03:04:05:06".into(),
            tx_total_bytes: 987,
            rx_total_bytes: 654,
            tx_rate_bytes_ps: 12.5,
            rx_rate_bytes_ps: 8.5,
            ipv4_address: Some("192.0.2.1".into()),
            ipv6_address: Some("2001:db8::1".into()),
            state: ConnectionState::Connected as i32,
            ..Default::default()
        };
        let mut metadata = Connection {
            hw_address: kernel.hw_address.clone(),
            state: ConnectionState::Unknown as i32,
            kind: ConnectionKind::Wired as i32,
            device_name: Some("Device".into()),
            tx_total_bytes: 1,
            rx_total_bytes: 2,
            ipv4_address: Some("192.0.2.2".into()),
            ipv6_address: Some("2001:db8::99".into()),
            ..Default::default()
        };
        merge_metadata(&mut kernel, &metadata, Some(&addresses));
        assert_eq!((kernel.tx_total_bytes, kernel.rx_total_bytes), (987, 654));
        assert_eq!(
            (kernel.tx_rate_bytes_ps, kernel.rx_rate_bytes_ps),
            (12.5, 8.5)
        );
        assert_eq!(kernel.ipv4_address.as_deref(), Some("192.0.2.2"));
        assert_eq!(kernel.ipv6_address.as_deref(), Some("2001:db8::1"));
        assert_eq!(kernel.state(), ConnectionState::Connected);
        assert_eq!(kernel.device_name.as_deref(), Some("Device"));

        let original = kernel.clone();
        metadata.hw_address = "01:02:03:04:05:07".into();
        metadata.device_name = Some("wrong interface".into());
        merge_metadata(&mut kernel, &metadata, Some(&addresses));
        assert_eq!(kernel, original);
        assert_eq!(
            merge_kernel_state(ConnectionState::Connected, ConnectionState::Disconnected),
            ConnectionState::Disconnected
        );
    }

    #[test]
    fn kernel_address_inventory_contains_loopback_when_present() {
        if Path::new("/sys/class/net/lo").exists() {
            if let Some(loopback) = addresses().get("lo") {
                assert!(loopback.ipv4.iter().all(|a| a.is_loopback()));
                assert!(loopback.ipv6.iter().all(|a| a.is_loopback()));
            }
        }
    }
}
