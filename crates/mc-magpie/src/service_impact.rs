/* Copyright 2027 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! On-demand, advisory systemd stop/restart impact evidence. Never controls services.
//! A warning is required even if evidence is empty or unavailable: dependencies can
//! change and applications outside the manager graph can lose their display.
#[cfg(test)]
use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::Service;
use crate::{Event, LatestSlot, Waker};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Stop,
    Restart,
}

/// Identity from a displayed service row, not a row index or a translated name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTarget {
    pub id: u64,
    pub name: String,
    pub user: bool,
    pub running: bool,
    pub pid: Option<u32>,
}

impl ServiceTarget {
    pub(crate) fn guard(&self) -> magpie_types::services::ServiceActionTarget {
        magpie_types::services::ServiceActionTarget {
            name: self.name.clone(),
            user: self.user,
            running: self.running,
            pid: self.pid,
        }
    }

    #[cfg(test)]
    fn matches(&self, user: &HashMap<u64, Service>, system: &HashMap<u64, Service>) -> bool {
        self.guard().matches(self.id, user, system)
    }
}

/// Verified names of currently active units related by stop-propagation edges.
/// The evidence is always advisory and excludes arbitrary process/display clients.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceImpact {
    pub units: Vec<String>,
    /// Some manager properties were inaccessible, invalid, or the query budget expired.
    pub incomplete: bool,
}

const PROPAGATES: [&str; 5] = [
    "RequiredBy",
    "RequisiteOf",
    "BoundBy",
    "ConsistsOf",
    "PropagatesStopTo",
];
const PROPERTIES: [&str; 8] = [
    "Id",
    "Names",
    "LoadState",
    "ActiveState",
    "RequiredBy",
    "RequisiteOf",
    "BoundBy",
    "ConsistsOf",
];
const MAX_UNITS: usize = 256;
const BUDGET: Duration = Duration::from_secs(2);
const MAX_OUTPUT: u64 = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Unit {
    id: String,
    names: BTreeSet<String>,
    active: bool,
    edges: BTreeSet<String>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-' | b'@' | b'\\')
        })
}

fn parse_units(text: &str) -> Result<(Vec<Unit>, bool), ()> {
    let mut malformed = false;
    let units: Vec<Unit> = text
        .split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .filter_map(|block| {
            let parsed = (|| {
                let mut properties = BTreeMap::new();
                for line in block.lines() {
                    let (key, value) = line.split_once('=').ok_or(())?;
                    if properties.insert(key, value).is_some() {
                        return Err(());
                    }
                }
                let id = properties.get("Id").filter(|id| valid_name(id)).ok_or(())?;
                if properties.get("LoadState") != Some(&"loaded") {
                    return Err(());
                }
                let mut names: BTreeSet<String> = properties
                    .get("Names")
                    .ok_or(())?
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                if !names.contains(*id) || !names.iter().all(|name| valid_name(name)) {
                    return Err(());
                }
                names.insert((*id).into());
                let active = match *properties.get("ActiveState").ok_or(())? {
                    "inactive" | "failed" => false,
                    "active" | "activating" | "reloading" | "deactivating" | "maintenance"
                    | "refreshing" => true,
                    _ => return Err(()),
                };
                let mut edges = BTreeSet::new();
                for key in PROPAGATES {
                    for edge in properties.get(key).ok_or(())?.split_whitespace() {
                        if !valid_name(edge) {
                            return Err(());
                        }
                        edges.insert(edge.to_owned());
                    }
                }
                Ok(Unit {
                    id: (*id).into(),
                    names,
                    active,
                    edges,
                })
            })();
            match parsed {
                Ok(unit) => Some(unit),
                Err(()) => {
                    malformed = true;
                    None
                }
            }
        })
        .collect();
    if malformed && units.is_empty() {
        Err(())
    } else {
        Ok((units, malformed))
    }
}

fn inspect(
    root: &str,
    mut show: impl FnMut(&[String]) -> Result<(Vec<Unit>, bool), ()>,
) -> ServiceImpact {
    let mut result = ServiceImpact::default();
    if !valid_name(root) {
        result.incomplete = true;
        return result;
    }
    let mut wanted = BTreeSet::from([root.to_owned()]);
    let mut seen_names = BTreeSet::new();
    let mut seen_ids = BTreeSet::new();
    let mut affected = BTreeSet::new();
    let mut root_id = None;
    while !wanted.is_empty() {
        let batch: Vec<_> = wanted
            .iter()
            .filter(|name| !seen_names.contains(*name))
            .take(32)
            .cloned()
            .collect();
        if batch.is_empty() {
            break;
        }
        if seen_ids.len() + batch.len() > MAX_UNITS || seen_names.len() > MAX_UNITS * 2 {
            result.incomplete = true;
            break;
        }
        let Ok((units, malformed)) = show(&batch) else {
            result.incomplete = true;
            break;
        };
        result.incomplete |= malformed;
        for name in batch {
            wanted.remove(&name);
            let mut matches = units.iter().filter(|unit| unit.names.contains(&name));
            let Some(unit) = matches.next() else {
                result.incomplete = true;
                seen_names.insert(name);
                continue;
            };
            if matches.any(|candidate| candidate != unit) {
                result.incomplete = true;
                seen_names.insert(name);
                continue;
            }
            if name == root {
                root_id = Some(unit.id.clone());
                if !unit.active {
                    result.incomplete = true;
                }
            }
            seen_names.extend(unit.names.iter().cloned());
            if !seen_ids.insert(unit.id.clone()) || !unit.active {
                continue;
            }
            if root_id.as_ref() != Some(&unit.id) {
                affected.insert(unit.id.clone());
            }
            wanted.extend(
                unit.edges
                    .iter()
                    .filter(|name| !seen_names.contains(*name))
                    .cloned(),
            );
        }
    }
    if let Some(root_id) = &root_id {
        affected.remove(root_id);
    } else {
        result.incomplete = true;
    }
    result.units = affected.into_iter().collect();
    result
}

fn read(target: &ServiceTarget) -> ServiceImpact {
    // OpenRC names and other manager types do not provide systemd graph evidence.
    if ![
        ".service",
        ".socket",
        ".mount",
        ".automount",
        ".timer",
        ".target",
        ".scope",
        ".slice",
        ".path",
        ".swap",
        ".device",
    ]
    .iter()
    .any(|suffix| target.name.ends_with(suffix))
    {
        return ServiceImpact {
            incomplete: true,
            ..Default::default()
        };
    }
    let deadline = Instant::now() + BUDGET;
    inspect(&target.name, |units| {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.as_millis() < 10 {
            return Err(());
        }
        // GNU/coreutils timeout bounds both the direct child and the output pipe.
        // If unavailable, treat this evidence as unknown (including minimal runtimes).
        let mut command = Command::new("timeout");
        command
            .arg("--signal=KILL")
            .arg(format!("{:.3}s", left.as_secs_f64()))
            .arg("systemctl");
        command.arg(if target.user { "--user" } else { "--system" });
        let mut properties = PROPERTIES.to_vec();
        properties.push("PropagatesStopTo");
        let mut child = command
            .args([
                "show",
                "--all",
                "--no-pager",
                "--no-ask-password",
                "--property",
            ])
            .arg(properties.join(","))
            .arg("--")
            .args(units)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ())?;
        let mut output = Vec::new();
        // Drain at most the explicit byte budget. Closing the pipe on excess output
        // prevents arbitrary dependency lists exhausting memory; timeout still reaps.
        let read = child.stdout.take().ok_or(()).and_then(|stdout| {
            stdout
                .take(MAX_OUTPUT + 1)
                .read_to_end(&mut output)
                .map_err(|_| ())
        });
        let status = child.wait().map_err(|_| ())?;
        if read.is_err() || output.len() as u64 > MAX_OUTPUT || !status.success() {
            return Err(());
        }
        parse_units(std::str::from_utf8(&output).map_err(|_| ())?)
    })
}

/// No idle polling or thread. At most one bounded query may be in flight, and the
/// result has its own one-item slot (cannot be lost behind unrelated events).
pub(crate) struct Worker {
    available: bool,
    busy: Arc<AtomicBool>,
    result: Arc<LatestSlot<Event>>,
    waker: Waker,
}

impl Worker {
    pub(crate) fn new(available: bool, waker: Waker) -> Self {
        Self {
            available,
            busy: Arc::new(AtomicBool::new(false)),
            result: Arc::new(LatestSlot::new()),
            waker,
        }
    }

    pub(crate) fn submit(&self, token: u64, target: ServiceTarget) -> bool {
        if !self.available
            || self
                .busy
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return false;
        }
        let busy = self.busy.clone();
        let result = self.result.clone();
        let waker = self.waker.clone();
        if std::thread::Builder::new()
            .name("mc-service-impact".into())
            .spawn(move || {
                let impact = read(&target);
                result.publish(Event::ServiceImpact {
                    token,
                    target,
                    impact,
                });
                busy.store(false, Ordering::Release);
                waker();
            })
            .is_err()
        {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }

    pub(crate) fn take(&self) -> Option<Event> {
        self.result.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(id: &str, aliases: &[&str], active: bool, edges: &[&str]) -> Unit {
        Unit {
            id: id.into(),
            names: std::iter::once(id)
                .chain(aliases.iter().copied())
                .map(str::to_owned)
                .collect(),
            active,
            edges: edges.iter().map(|edge| (*edge).into()).collect(),
        }
    }

    #[test]
    fn canonical_alias_cycle_and_reordered_results_keep_all_unit_kinds() {
        let all = [
            unit(
                "kwin.service",
                &["alias.service"],
                true,
                &["session.target", "a.service"],
            ),
            unit("session.target", &[], true, &["alias.service", "b.socket"]),
            unit("a.service", &[], false, &["inactive-dep.service"]),
            unit("inactive-dep.service", &[], true, &[]),
            unit("b.socket", &[], true, &[]),
        ];
        let result = inspect("alias.service", |names| {
            let units: Vec<_> = all
                .iter()
                .rev()
                .filter(|unit| names.iter().any(|name| unit.names.contains(name)))
                .cloned()
                .collect();
            // systemctl can repeat equal canonical blocks for aliases in the same batch.
            Ok((
                units.iter().cloned().chain(units.iter().cloned()).collect(),
                false,
            ))
        });
        assert!(!result.incomplete);
        assert_eq!(result.units, ["b.socket", "session.target"]);
    }

    #[test]
    fn missing_properties_and_replies_are_incomplete() {
        assert!(parse_units("Id=a.service\nActiveState=active").is_err());
        let root = unit(
            "root.service",
            &[],
            true,
            &["dep.target", "missing.service"],
        );
        let dep = unit("dep.target", &[], true, &[]);
        let result = inspect("root.service", |names| {
            Ok((
                [root.clone(), dep.clone()]
                    .into_iter()
                    .filter(|unit| names.contains(&unit.id))
                    .collect(),
                false,
            ))
        });
        assert!(result.incomplete);
        assert_eq!(result.units, ["dep.target"]);
    }

    #[test]
    fn invalid_unit_names_cannot_expand_systemctl_patterns() {
        for name in [
            "-all",
            "*.service",
            "a.service\nb.service",
            "",
            "[ab].service",
        ] {
            assert!(inspect(name, |_| panic!("invalid name queried")).incomplete);
        }
    }

    #[test]
    fn confirmed_identity_never_selects_another_manager_or_incarnation() {
        let target = ServiceTarget {
            id: 8,
            name: "target.service".into(),
            user: true,
            running: true,
            pid: Some(12),
        };
        let service = Service {
            id: 8,
            name: target.name.clone(),
            running: true,
            pid: Some(12),
            ..Default::default()
        };
        let mut user = HashMap::from([(8, service.clone())]);
        let mut system = HashMap::new();
        assert!(target.matches(&user, &system));
        system.insert(8, service.clone());
        assert!(!target.matches(&user, &system));
        system.clear();
        user.get_mut(&8).unwrap().pid = Some(13);
        assert!(!target.matches(&user, &system));
        user.get_mut(&8).unwrap().pid = Some(12);
        user.get_mut(&8).unwrap().running = false;
        assert!(!target.matches(&user, &system));
        user.remove(&8);
        assert!(!target.matches(&user, &system));
    }
}
