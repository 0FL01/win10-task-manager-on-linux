/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! What else ends when a service is stopped or restarted.
//!
//! Two sources, both readable without privileges: systemd knows which units stop together with
//! the service, and the kernel knows which processes are connected to the Wayland and X11 sockets
//! it serves. The second one matters for a compositor: programs lose their windows although no
//! unit depends on it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::process::{Command, Stdio};

use crate::sockets::{dump_unix, socket_inode, UnixSocket};

/// Units that stop when the unit they are listed in stops.
const STOP_WITH_IT: [&str; 5] = [
    "RequiredBy",
    "RequisiteOf",
    "BoundBy",
    "ConsistsOf",
    "PropagatesStopTo",
];
/// Units that the unit they are listed in keeps running.
const NEEDS: [&str; 4] = ["Requires", "Requisite", "BindsTo", "Wants"];
/// The reverse of [`NEEDS`].
const NEEDED_BY: [&str; 4] = ["RequiredBy", "RequisiteOf", "BoundBy", "WantedBy"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayClient {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceImpact {
    /// Running services and scopes that stop with the service
    pub units: Vec<String>,
    /// Processes that have their windows through the service
    pub display_clients: Vec<DisplayClient>,
}

impl ServiceImpact {
    pub fn is_empty(&self) -> bool {
        self.units.is_empty() && self.display_clients.is_empty()
    }

    /// Reads the impact of stopping `unit` of the user's or the system's service manager.
    pub fn read(unit: &str, user: bool) -> Result<Self, String> {
        let mut show = |units: &[String]| systemctl_show(units, user);
        let (stopping, service) = stopping_units(unit, &mut show)?;
        let units = stopping
            .into_iter()
            .filter(|name| name.ends_with(".service") || name.ends_with(".scope"))
            .collect();
        // The login manager starts the display server in the session of the user
        let every_display = service
            .list("Names")
            .any(|n| n == "display-manager.service");
        Ok(Self {
            units,
            display_clients: display_clients(service.get("ControlGroup"), every_display)
                .map_err(|e| e.to_string())?,
        })
    }
}

#[derive(Debug, Clone, Default)]
struct Unit(HashMap<String, String>);

impl Unit {
    fn get(&self, property: &str) -> &str {
        self.0.get(property).map_or("", String::as_str)
    }

    fn list(&self, property: &str) -> impl Iterator<Item = &str> {
        self.get(property).split_whitespace()
    }

    fn lists<'a>(&'a self, properties: &'a [&str]) -> impl Iterator<Item = String> + 'a {
        properties
            .iter()
            .flat_map(|property| self.list(property).map(str::to_owned))
    }

    fn is_active(&self) -> bool {
        matches!(
            self.get("ActiveState"),
            "active" | "activating" | "reloading"
        )
    }
}

/// Properties of units, by name, in the order asked.
fn systemctl_show(units: &[String], user: bool) -> Result<Vec<Unit>, String> {
    let mut properties = vec![
        "Id",
        "Names",
        "ActiveState",
        "ControlGroup",
        "StopWhenUnneeded",
    ];
    properties.extend(STOP_WITH_IT);
    properties.extend(NEEDS);
    properties.push("WantedBy");
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let output = command
        .args(["show", "--no-pager", "--property", &properties.join(",")])
        .arg("--")
        .args(units)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(parse_show(&String::from_utf8_lossy(&output.stdout)))
}

/// `systemctl show` separates units with an empty line.
fn parse_show(text: &str) -> Vec<Unit> {
    text.split("\n\n")
        .map(|block| {
            Unit(
                block
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect(),
            )
        })
        .filter(|unit| !unit.0.is_empty())
        .collect()
}

/// Reads the properties of units, in the order asked.
type ShowUnits<'a> = dyn FnMut(&[String]) -> Result<Vec<Unit>, String> + 'a;

/// Running units that stop with `service`, without itself, and the service.
fn stopping_units(service: &str, show: &mut ShowUnits) -> Result<(BTreeSet<String>, Unit), String> {
    let mut known: BTreeMap<String, Unit> = BTreeMap::new();
    let mut load = |names: Vec<String>, known: &mut BTreeMap<String, Unit>| {
        let names: BTreeSet<String> = names
            .into_iter()
            .filter(|name| !known.contains_key(name))
            .collect();
        let names: Vec<String> = names.into_iter().collect();
        // Far below the limit of a command line
        for part in names.chunks(200) {
            let units = show(part)?;
            if units.len() != part.len() {
                return Err("systemctl: unexpected answer".to_owned());
            }
            known.extend(part.iter().cloned().zip(units));
        }
        Ok(())
    };
    let first = service.to_owned();
    load(vec![first.clone()], &mut known)?;
    let mut stopping = BTreeSet::from([first.clone()]);
    let mut pending = vec![first];
    loop {
        while !pending.is_empty() {
            let next: Vec<String> = pending
                .iter()
                .flat_map(|name| known[name].lists(&STOP_WITH_IT))
                .collect();
            load(next.clone(), &mut known)?;
            pending = next
                .into_iter()
                .filter(|name| known[name].is_active() && stopping.insert(name.clone()))
                .collect();
        }
        // What runs only while something needs it
        let needed: Vec<String> = stopping
            .iter()
            .flat_map(|name| known[name].lists(&NEEDS))
            .filter(|name| !stopping.contains(name))
            .collect();
        load(needed.clone(), &mut known)?;
        let candidates: BTreeSet<String> = needed
            .into_iter()
            .filter(|name| known[name].is_active() && known[name].get("StopWhenUnneeded") == "yes")
            .collect();
        let users = candidates
            .iter()
            .flat_map(|name| known[name].lists(&NEEDED_BY))
            .collect();
        load(users, &mut known)?;
        for name in candidates {
            let still_needed = known[&name]
                .lists(&NEEDED_BY)
                .any(|user| known[&user].is_active() && !stopping.contains(&user));
            if !still_needed {
                stopping.insert(name.clone());
                pending.push(name);
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    stopping.remove(service);
    let service = known.remove(service).unwrap_or_default();
    Ok((stopping, service))
}

fn is_display_socket(path: &str) -> bool {
    path.contains("/.X11-unix/X")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("wayland-"))
}

fn is_inside(cgroup: &str, parent: &str) -> bool {
    cgroup
        .strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Clients of the display sockets that the processes of a control group listen on.
fn display_clients(cgroup: &str, every_display: bool) -> std::io::Result<Vec<DisplayClient>> {
    if cgroup.is_empty() && !every_display {
        return Ok(vec![]);
    }
    let sockets = dump_unix()?;
    let holders = socket_holders();
    let serves = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|text| {
            text.lines()
                .filter_map(|line| line.strip_prefix("0::"))
                .any(|path| is_inside(path, cgroup))
        })
    };
    let clients = clients_of(&sockets, &holders, |pid| every_display || serves(pid));
    Ok(clients
        .into_iter()
        .filter_map(|pid| {
            let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
            Some(DisplayClient {
                pid,
                name: name.trim_end().to_owned(),
            })
        })
        .collect())
}

fn clients_of(
    sockets: &[UnixSocket],
    holders: &HashMap<u64, Vec<u32>>,
    serves: impl Fn(u32) -> bool,
) -> BTreeSet<u32> {
    let pids = |inode: u64| holders.get(&inode).into_iter().flatten().copied();
    let displays: Vec<&UnixSocket> = sockets
        .iter()
        .filter(|socket| is_display_socket(&socket.name))
        .collect();
    let served: HashSet<&str> = displays
        .iter()
        .filter(|socket| socket.listening && pids(socket.inode).any(&serves))
        .map(|socket| socket.name.as_str())
        .collect();
    let served: Vec<&UnixSocket> = displays
        .into_iter()
        .filter(|socket| served.contains(socket.name.as_str()))
        .collect();
    // The end of a connection at the server has the name of the listening socket
    let servers: HashSet<u32> = served.iter().flat_map(|s| pids(s.inode)).collect();
    served
        .iter()
        .filter(|socket| !socket.listening)
        .flat_map(|socket| pids(socket.peer))
        .filter(|pid| !servers.contains(pid))
        .collect()
}

/// Processes that hold each socket, as far as `/proc/PID/fd` is readable.
fn socket_holders() -> HashMap<u64, Vec<u32>> {
    let mut holders: HashMap<u64, Vec<u32>> = HashMap::new();
    let pids = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    for pid in pids {
        let Ok(files) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for file in files.flatten() {
            let inode = std::fs::read_link(file.path()).map_or(0, |link| socket_inode(&link));
            if inode != 0 {
                holders.entry(inode).or_default().push(pid);
            }
        }
    }
    holders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stopping(service: &str, units: &str) -> Vec<String> {
        let all: HashMap<String, Unit> = parse_show(units)
            .into_iter()
            .map(|unit| (unit.get("Id").to_owned(), unit))
            .collect();
        let mut show = |names: &[String]| {
            Ok(names
                .iter()
                .map(|name| all.get(name).cloned().unwrap_or_default())
                .collect())
        };
        let (units, _) = stopping_units(service, &mut show).unwrap();
        units.into_iter().collect()
    }

    /// The chain of a Plasma session: nothing depends on the compositor but one target.
    #[test]
    fn a_session_ends_with_its_compositor() {
        let units = "\
Id=kwin.service\nActiveState=active\nBoundBy=wayland.target\n
Id=wayland.target\nActiveState=active\nRequires=session.target\nBindsTo=kwin.service\n
Id=session.target\nActiveState=active\nStopWhenUnneeded=yes\nRequiredBy=wayland.target\nConsistsOf=app.service stopped.service\n
Id=app.service\nActiveState=active\n
Id=stopped.service\nActiveState=inactive\n";
        assert_eq!(
            stopping("kwin.service", units),
            ["app.service", "session.target", "wayland.target"]
        );
        assert!(stopping("app.service", units).is_empty());
    }

    #[test]
    fn a_unit_that_is_still_needed_stays() {
        let units = "\
Id=a.service\nActiveState=active\nWants=shared.service plain.service\n
Id=shared.service\nActiveState=active\nStopWhenUnneeded=yes\nWantedBy=a.service b.service\n
Id=plain.service\nActiveState=active\nStopWhenUnneeded=no\nWantedBy=a.service\n
Id=b.service\nActiveState=active\nWants=shared.service\n";
        assert!(stopping("a.service", units).is_empty());
        let stopped = units.replace(
            "Id=b.service\nActiveState=active",
            "Id=b.service\nActiveState=inactive",
        );
        assert_eq!(stopping("a.service", &stopped), ["shared.service"]);
    }

    #[test]
    fn clients_are_the_other_ends_of_the_served_displays() {
        let socket = |inode, peer, name: &str, listening| UnixSocket {
            inode,
            peer,
            name: name.into(),
            listening,
        };
        let sockets = [
            socket(1, 0, "/run/user/1000/wayland-1", true),
            socket(2, 3, "/run/user/1000/wayland-1", false),
            socket(3, 2, "", false),
            socket(4, 0, "/run/user/1000/wayland-2", true),
            socket(5, 6, "/run/user/1000/wayland-2", false),
            socket(6, 5, "", false),
            socket(7, 8, "/run/user/1000/bus", false),
            socket(8, 7, "", false),
        ];
        // 10: compositor, 11: its client, 12: another compositor, 13: client of that one
        let holders = HashMap::from([
            (1, vec![10]),
            (2, vec![10]),
            (3, vec![11, 10]),
            (4, vec![12]),
            (5, vec![12]),
            (6, vec![13]),
            (8, vec![14]),
        ]);
        let clients = clients_of(&sockets, &holders, |pid| pid == 10);
        assert_eq!(clients, BTreeSet::from([11]));
    }

    #[test]
    fn display_sockets_and_groups_are_told_by_their_names() {
        assert!(is_display_socket("/run/user/1000/wayland-0"));
        assert!(is_display_socket("@/tmp/.X11-unix/X1"));
        assert!(!is_display_socket("/run/user/1000/pipewire-0"));
        assert!(is_inside("/a/b.service/c", "/a/b.service"));
        assert!(!is_inside("/a/b.service2", "/a/b.service"));
    }

    /// Prints the impact of `SERVICE` (`user:` before units of the user) on this machine.
    #[test]
    #[ignore = "reads the live system"]
    fn live() {
        let service = std::env::var("SERVICE").unwrap();
        let (unit, user) = service
            .strip_prefix("user:")
            .map_or((service.as_str(), false), |unit| (unit, true));
        let start = std::time::Instant::now();
        let impact = ServiceImpact::read(unit, user);
        eprintln!("{:?}\n{impact:#?}", start.elapsed());
    }
}
