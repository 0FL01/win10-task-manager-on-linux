# NixOS telemetry without optional desktop providers

## Baseline and root causes
The released v1.2.85 package (4f8682474b987037781f838384255ac4ace36a27) was tested in actual NixOS VMs as a normal user with independent kernel and systemd witnesses, real TCP and disk load. On a 512 MiB disk with UDisks2 absent, the raw device-sector count 1048576 was reported as bytes instead of 536870912, and the mounted filesystem was missing. A kernel network interface with positive traffic was absent 0/24 mature snapshots without NetworkManager. With NM present, the initial process TCP owner and virtual DIMM inventory races also reproduced. These defects are not exclusive to NixOS; optional providers and startup order vary across Linux environments.

Initial fallback prototype restored disk, network inventory, process TCP attribution and DIMM inventory. In v2, 140 repeated check passes across four modes and two failures remained: NM active/unmanaged initial network cumulative counts stale by tens of MiB while traffic continued. Native 125 tests and exact Nix build passed. That prototype was not published. Distinguish stale telemetry from missing metadata; do not lower freshness thresholds.

## Acceptance contract
- Stable fixes: multiply Linux sysfs disk size units by 512 with checked arithmetic; use real mounted filesystem information when UDisks is unavailable; seed actual initial memory-device cache; bound negative TCP ownership retry.
- Network: independent kernel sample at IPC boundary; separate optional NM enrichment. No D-Bus provider lock on counter path, no metadata overwrite of kernel byte counts, no fake zero for disappearing interfaces, no invented link speed; validate interface identity and current address membership, preserve fresh wireless metadata and real connection transitions.
- Deterministic blocked-provider and expiry test, backend unit tests and native exact toolchain/CI.
- Real NixOS installed-package regression with NetworkManager/UDisks, NM SIGSTOP/CONT in guest, unmanaged interface, runtime NM absence, and both providers absent at boot:
  `nix build --print-build-logs --no-link .#nixos-metrics`
  and `nix build --print-build-logs --no-link .#nixos-metrics-minimal`.
  These are opt-in VM tests; the normal native CI executes the deterministic backend and platform unit tests. VM tests independently sample /proc, /sys, udev, statvfs and systemd; every exercised check is required to pass, including raw capture-time counter freshness and initial inventory. Hardware unexercised is not counted as passed. No personal readings or real host data are committed.
- Physical GPU, temperatures/fans, real CPU frequency, battery/UPS, SMART, optional privileged hardware helper, real Wi-Fi link characteristics and separate Hyprland focus-loss ANR remain outside virtual qualification.

Record the measured v3 results and review decisions before promoting.

## v3 qualification, December 26

- Actual Rust 1.96.1: both workspace fmt gates, platform 14/14 debug,
  backend/platform/types 126 passed and one ignored in release, full root
  workspace 358 passed and 11 ignored, locked all-target Clippy green. The
  blocked-provider test passed in both debug and release.
- Actual installed Nix package compiled and installCheck completed (15m58s,
  Nix 2.36.1 disposable container, sandbox disabled only for local lab).
- First strict VM trial confirmed original CPU-aligned counter check and
  all 40/40 or 30/30 startup interface checks, even with NM deliberately
  stopped. The new capture-time comparison failed in two cases. The
  observer was taking expensive PID/memory samples after consuming a queue
  of already-emitted capture markers. We retained the failing trial and
  ran the *same installed application* again, sampling only network counters
  immediately in the reader on receipt of each marker. The tolerance is
  unchanged (8 MiB), and the previous CPU-aligned gate is also retained.
  Measured observer queue lag full mode median 4.134s and maximum 9.776s;
  other modes max 6.218–7.976s (minimal 6.657s). Actual capture CPU ages
  median 1.22–1.62s. Thus the original new gate's two failures were due to
  the test's delayed reference, not a stalled network counter. Both corrected
  test derivations completed with exit 0.
- Corrected independent VM results, repeating checks per configuration:

| Mode | Passed | Failed | Max TX delta at receipt |
|---|---:|---:|---:|
| NM + UDisks | 40 | 0 | 411234 B |
| NM process stopped during real TCP load | 35 | 0 | 274156 B |
| NM active, interface unmanaged | 35 | 0 | 274156 B |
| NM stopped normally | 35 | 0 | 274156 B |
| NM and UDisks absent from boot | 40 | 0 | 411234 B |

185 repeated exercised checks passed, 0 failed, 20 repeated unexercised
hardware checks and 5 repeated inventory-only GPU checks. This is not a
claim of 185 different physical sensors. All five modes have exact disk
capacity 536870912 B, partition used 67647488 B and virtual DIMM 2147483648 B.
All network interfaces are present in every captured startup snapshot.
While the actual NetworkManager process was stopped, interface rate
1056652.20 B/s vs kernel 1056673.45 B/s; process TCP peak 1128178 B/s.
Minimal configuration rate 1069750.27 vs 1053572.46 B/s.
No physical NixOS GPU/SMART/battery/privileged helper claims. Separate
Hyprland focus-loss investigation remains separate from the telemetry fix.
