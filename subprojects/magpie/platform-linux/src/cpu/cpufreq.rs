/* src/cpu/cpufreq.rs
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

use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::read_u64;

// Track whether we're using BogoMIPS estimate for frequency
static USING_BOGOMIPS: AtomicBool = AtomicBool::new(false);

pub fn base() -> Option<u64> {
    if let Some(freq) = read_u64(
        "/sys/devices/system/cpu/cpu0/cpufreq/base_frequency",
        "base frequency",
    ) {
        return Some(freq);
    }

    if let Some(freq) = read_u64(
        "/sys/devices/system/cpu/cpu0/cpufreq/bios_limit",
        "base frequency",
    ) {
        return Some(freq);
    }

    if let Some(freq) = read_u64(
        "/sys/devices/system/cpu/cpu0/acpi_cppc/nominal_freq",
        "base frequency",
    ) {
        return Some(freq * 1000);
    }

    None
}

// Heterogeneous CPUs can expose a different maximum for each cluster. The
// scaling maximum is a mutable policy limit, not the hardware capability.
pub fn maximum() -> Option<u64> {
    glob::glob("/sys/devices/system/cpu/cpufreq/policy*/cpuinfo_max_freq")
        .ok()?
        .flatten()
        .filter_map(|path| read_u64(path.to_str()?, "maximum frequency"))
        .filter(|&khz| khz != 0)
        .max()
}

#[derive(Debug, PartialEq, Eq)]
enum ProcSpeed {
    Mhz(u64),
    BogoMips(u64),
}

fn parse_proc_cpuinfo(cpuinfo: &str) -> Option<ProcSpeed> {
    let mut mhz = 0u64;
    let mut bogomips = 0u64;
    for (key, value) in cpuinfo.lines().filter_map(|line| line.split_once(':')) {
        let key = key.trim();
        let target = if matches!(key, "cpu MHz" | "CPU MHz" | "clock") {
            &mut mhz
        } else if key.eq_ignore_ascii_case("bogomips") {
            &mut bogomips
        } else {
            continue;
        };
        let value = value.trim().trim_end_matches("MHz").trim();
        let Ok(value) = value.parse::<f64>() else {
            continue;
        };
        if value.is_finite() && value > 0. {
            *target = (*target).max(value as u64);
        }
    }

    // Always prefer a genuine frequency to a delay-loop calibration value,
    // regardless of the relative magnitudes.
    if mhz > 0 {
        Some(ProcSpeed::Mhz(mhz))
    } else if bogomips > 0 {
        Some(ProcSpeed::BogoMips(bogomips))
    } else {
        None
    }
}

// Adapted from `sysinfo` crate, linux/cpu.rs:415
pub fn current() -> u64 {
    #[inline(always)]
    fn read_sys_cpufreq() -> Option<u64> {
        let mut result = 0_u64;

        let sys_dev_cpu = match std::fs::read_dir("/sys/devices/system/cpu/cpufreq") {
            Ok(d) => d,
            Err(e) => {
                log::debug!(
                    "Failed to read frequency: Failed to open `/sys/devices/system/cpu/cpufreq`: {e}"
                );
                return None;
            }
        };

        let cpu_entries = sys_dev_cpu.filter_map(|d| d.ok()).filter(|d| {
            d.file_name().as_bytes().starts_with(b"policy")
                && d.file_type().is_ok_and(|ty| ty.is_dir())
        });

        let mut buffer = String::new();
        for cpu in cpu_entries {
            buffer.clear();

            let mut path = cpu.path();
            path.push("scaling_cur_freq");

            let Some(freq) = read_u64(path.to_string_lossy().as_ref(), "current frequency") else {
                continue;
            };

            result = result.max(freq);
        }

        if result > 0 {
            Some(result / 1000)
        } else {
            None
        }
    }

    #[inline(always)]
    fn read_proc_cpuinfo() -> Option<ProcSpeed> {
        let cpuinfo = match std::fs::read_to_string("/proc/cpuinfo") {
            Ok(s) => s,
            Err(e) => {
                log::debug!("Failed to read frequency: Failed to open `/proc/cpuinfo`: {e}");
                return None;
            }
        };

        let speed = parse_proc_cpuinfo(&cpuinfo);
        if speed.is_none() {
            log::debug!("No CPU frequency or BogoMIPS information found in /proc/cpuinfo");
        }
        speed
    }

    if let Some(freq) = read_sys_cpufreq() {
        USING_BOGOMIPS.store(false, Ordering::Relaxed);
        return freq;
    }

    match read_proc_cpuinfo() {
        Some(ProcSpeed::Mhz(freq)) => {
            USING_BOGOMIPS.store(false, Ordering::Relaxed);
            freq
        }
        Some(ProcSpeed::BogoMips(calibration)) => {
            log::debug!("Using BogoMIPS value as frequency fallback: {calibration}");
            USING_BOGOMIPS.store(true, Ordering::Relaxed);
            calibration
        }
        None => {
            USING_BOGOMIPS.store(false, Ordering::Relaxed);
            0
        }
    }
}

pub fn driver() -> Option<String> {
    if USING_BOGOMIPS.load(Ordering::Relaxed) {
        return Some("bogomips".to_string());
    }

    match std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver") {
        Ok(content) => Some(content.trim().to_string()),
        Err(e) => {
            log::debug!("Could not read cpufreq driver from `/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver`: {e}");
            None
        }
    }
}

pub fn governor() -> Option<String> {
    match std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor") {
        Ok(content) => Some(content.trim().to_string()),
        Err(e) => {
            log::debug!("Could not read cpufreq governor from `/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor`: {e}");
            None
        }
    }
}

pub fn power_preference() -> Option<String> {
    match std::fs::read_to_string(
        "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
    ) {
        Ok(content) => Some(content.trim().to_string()),
        Err(e) => {
            log::debug!(
                "Could not read power preference from `/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference`: {e}"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_proc_cpuinfo, ProcSpeed};

    #[test]
    fn proc_cpuinfo_retains_the_actual_source_and_prefers_real_frequency() {
        assert_eq!(
            parse_proc_cpuinfo("BogoMIPS\t: 24.00"),
            Some(ProcSpeed::BogoMips(24))
        );
        assert_eq!(
            parse_proc_cpuinfo("bogomips\t: 5000.00"),
            Some(ProcSpeed::BogoMips(5000))
        );
        assert_eq!(
            parse_proc_cpuinfo("BogoMIPS\t: 5000.00\ncpu MHz\t: 80.50"),
            Some(ProcSpeed::Mhz(80))
        );
        assert_eq!(
            parse_proc_cpuinfo("CPU MHz : 1800\nclock : 3200.5MHz\nbogomips : 7600.0"),
            Some(ProcSpeed::Mhz(3200))
        );
        assert_eq!(
            parse_proc_cpuinfo("cpu MHz : 0\nBogoMIPS : 48\nBogoMIPS : 24"),
            Some(ProcSpeed::BogoMips(48))
        );
        assert_eq!(
            parse_proc_cpuinfo("cpu MHz : NaN\nclock : inf\nbogomips : -1"),
            None
        );
    }
}
