/* src/apps.rs
 *
 * Copyright 2025 Mission Center Developers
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

use std::collections::{HashMap, HashSet};
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::Arc;

use freedesktop_icons::{default_theme_gtk, lookup};

use magpie_platform::apps::{App, Icon, IconKind, SharedIcons};
use magpie_platform::processes::Process;
use magpie_platform::profile::{Phase, Span};
use magpie_platform::Mutex;

mod private_launcher;

const APP_IGNORELIST: &[&str] = &[
    "guake-prefs",
    "org.codeberg.dnkl.foot-server",
    "org.codeberg.dnkl.footclient",
];

struct ProcessNewType(Process);

impl app_rummage::Process for ProcessNewType {
    fn pid(&self) -> NonZero<u32> {
        NonZero::new(self.0.pid).expect("PID must never be zero")
    }

    fn executable_path(&self) -> Option<PathBuf> {
        if self.0.exe.is_empty() {
            None
        } else {
            Some(PathBuf::from(&self.0.exe))
        }
    }

    fn name(&self) -> &str {
        &self.0.name
    }

    fn cmdline(&self) -> &[String] {
        &self.0.cmd
    }
}

pub struct AppCache {
    apps: Vec<App>,
    cached_icons: SharedIcons,
    unresolved_icons: HashMap<String, String>,
}

impl AppCache {
    fn replace_apps(&mut self, apps: Vec<App>) {
        // A client may still be requesting icons for the last published app list
        // while the next one is being collected. Keep both generations available.
        let keep: HashSet<&str> = self
            .apps
            .iter()
            .chain(&apps)
            .map(|app| app.id.as_str())
            .collect();
        self.cached_icons.retain(|id, _| keep.contains(id.as_str()));
        self.apps = apps;
    }
}

impl magpie_platform::apps::AppCache for AppCache {
    fn new() -> Self
    where
        Self: Sized,
    {
        Self {
            apps: Vec::new(),
            cached_icons: HashMap::new(),
            unresolved_icons: HashMap::new(),
        }
    }

    fn refresh(&mut self, processes: &Mutex<HashMap<u32, Process>>) {
        let start = std::time::Instant::now();

        let mut inventory = Span::new(Phase::AppsInventory);
        let mut installed_apps = app_rummage::installed_apps();
        for app in APP_IGNORELIST {
            installed_apps.remove(*app);
        }
        inventory.items(installed_apps.len());
        drop(inventory);

        let mut snapshot = Span::new(Phase::AppsSnapshot);
        let processes = processes
            .lock()
            .values()
            .map(|p| ProcessNewType(p.clone()))
            .collect::<Vec<_>>();
        snapshot.items(processes.len());
        drop(snapshot);

        let mut matching = Span::new(Phase::AppsMatching);
        let mut running_apps = app_rummage::running_apps(&installed_apps, &processes);
        private_launcher::add_private_launcher_apps(&installed_apps, &processes, &mut running_apps);

        for (running_app, _) in &running_apps {
            let Some(icon) = running_app.icon.as_ref() else {
                self.cached_icons
                    .insert(running_app.id.to_string(), Arc::new(Icon { icon: None }));
                continue;
            };

            if !self.cached_icons.contains_key(running_app.id.as_ref())
                && !self.unresolved_icons.contains_key(running_app.id.as_ref())
            {
                self.unresolved_icons
                    .insert(running_app.id.to_string(), icon.to_string());
            }
        }

        let apps = running_apps
            .drain(..)
            .map(|(app, mut pids)| App {
                id: app.id.as_ref().to_string(),
                name: app.name.as_ref().to_string(),
                command: app
                    .exec
                    .as_ref()
                    .map(|exec| exec.as_ref().to_string())
                    .unwrap_or(String::new()),
                pids: pids.drain(..).map(NonZero::<u32>::get).collect(),
            })
            .collect();
        self.replace_apps(apps);
        matching.items(processes.len());
        drop(matching);

        log::debug!(
            "PERF: Refreshed process information in {:?}",
            start.elapsed()
        );
    }

    fn refresh_icons(&mut self) {
        let mut icons = Span::new(Phase::AppsIcons);
        icons.items(self.unresolved_icons.len());
        let start = std::time::Instant::now();

        // Resolve once for this batch, not by spawning gsettings for every icon.
        let theme = (!self.unresolved_icons.is_empty())
            .then(|| default_theme_gtk().unwrap_or_else(|| "hicolor".into()));

        for (appid, icon) in self.unresolved_icons.drain() {
            // We can't access `/snap` when packaged as a Snap, we can go through the hostfs though.
            // So update the icon path to reflect this change.
            let icon = if crate::is_snap() && icon.starts_with("/snap") {
                format!("{}{}", "/var/lib/snapd/hostfs", icon)
            } else {
                icon.to_string()
            };

            let resolved_icon = if std::fs::exists(&icon).unwrap_or(false) {
                match std::fs::read(&icon) {
                    Ok(bytes) => Icon {
                        icon: Some(IconKind::Data(bytes)),
                    },
                    Err(e) => {
                        log::warn!("Failed to read icon {icon} for {appid} ({e})");
                        Icon {
                            icon: Some(IconKind::Id(icon)),
                        }
                    }
                }
            } else {
                let svgpath = lookup(&icon)
                    .force_svg()
                    .with_cache()
                    .with_size(64)
                    .with_theme(theme.as_deref().unwrap_or("hicolor"))
                    .find();

                let svgfile = svgpath.as_ref().and_then(|path| std::fs::read(path).ok());
                if let Some(bytes) = svgfile {
                    log::debug!("Using {:?} for {} ", svgpath, appid);

                    Icon {
                        icon: Some(IconKind::Data(bytes)),
                    }
                } else {
                    Icon {
                        icon: Some(IconKind::Id(icon)),
                    }
                }
            };

            self.cached_icons.insert(appid, Arc::new(resolved_icon));
        }

        log::debug!("App Icon cache refreshed in {:?}", start.elapsed());
    }

    fn cached_entries(&self) -> &[App] {
        &self.apps
    }

    fn cached_icons(&self) -> SharedIcons {
        self.cached_icons.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magpie_platform::apps::AppCache as _;

    #[test]
    fn keep_previous_and_current_app_icons_only() {
        let mut cache = AppCache::new();
        let app = |id: &str| App {
            id: id.into(),
            ..Default::default()
        };
        cache.apps = vec![app("previous"), app("running")];
        for id in ["expired", "previous", "running", "new"] {
            cache
                .cached_icons
                .insert(id.into(), Arc::new(Icon { icon: None }));
        }
        let published = cache.cached_icons();
        cache.replace_apps(vec![app("running"), app("new")]);
        assert_eq!(cache.cached_icons.len(), 3);
        assert!(!cache.cached_icons.contains_key("expired"));
        assert!(published.contains_key("expired"));
        cache.replace_apps(vec![app("running"), app("new")]);
        assert!(!cache.cached_icons.contains_key("previous"));
        assert!(cache.cached_icons.contains_key("running"));
        assert!(cache.cached_icons.contains_key("new"));
        cache.replace_apps(vec![]);
        cache.replace_apps(vec![]);
        assert!(cache.cached_icons.is_empty());
    }

    #[test]
    fn published_icons_share_payload_and_survive_replacement() {
        let mut cache = AppCache::new();
        let data = IconKind::Data(vec![7; 65536]);
        cache.cached_icons.insert(
            "app".into(),
            Arc::new(Icon {
                icon: Some(data.clone()),
            }),
        );
        let published = cache.cached_icons();
        assert!(Arc::ptr_eq(&cache.cached_icons["app"], &published["app"]));
        cache
            .cached_icons
            .insert("app".into(), Arc::new(Icon { icon: None }));
        assert_eq!(published["app"].icon.as_ref(), Some(&data));
        assert!(cache.cached_icons()["app"].icon.is_none());
    }
}
