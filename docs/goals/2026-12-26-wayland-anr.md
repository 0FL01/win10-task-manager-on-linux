# NixOS/Hyprland focus-loss investigation — 2026-12-26

## Symptom and scope

Reported in [issue #16](https://github.com/0FL01/win10-task-manager-on-linux/issues/16#issuecomment-8086049554).
The independent reproducer uses the actual v1.2.85 package in a NixOS TCG VM,
Hyprland 0.57.2 (11cbc6c57), virtio-gpu DRM, Mesa software rendering,
and an ordinary session user (UID 1000). There is no physical NixOS/Hyprland
test machine available. We did not reproduce a same-workspace focus change
alone; moving the native Wayland Glow window to a hidden workspace was the
reliable trigger. This demonstrates one actual compositor ANR, not every
possible cause of the reporter's symptom.

## Evidence and causal mechanism

A healthy foot Wayland client is the negative control; the same lab-owned
client explicitly stopped with SIGSTOP is the positive control. Hyprland's
actual ANR dialog activated for STOP and cleared after SIGCONT. On unmodified
v1.2.85, Glow/native Wayland reproduced ANR while hidden and recovered on
refocus. Glow/XWayland, WGPU/Wayland and WGPU/XWayland did not reproduce it in
the four-cell baseline. Repeated serial numbers in the Wayland trace are
counted by FIFO, not collapsed to unique serial numbers.

The diagnostic native Wayland run observed zero delivered ping/pong pairs
while the Glow client was hidden with a real ANR dialog. A debugger snapshot
taken after that uninstrumented observation showed the UI thread in ppoll,
wl_display dispatch, Mesa dri2_wl_surface_throttle and
dri2_wl_swrast_swap_buffers, eglSwapBuffers, glutin swap_buffers and eframe
run_ui_and_paint. After refocus the event loop resumed. The same binary with
Mesa vblank_mode=0 (diagnostic only) answered 9/9 hidden pings without ANR;
WGPU answered 9/9. The diagnostic stack without blocking EGL swap showed
normal calloop/winit polling. This isolates event-loop blockage, not CPU
utilization, the clipboard warning, or the Nix packaging mechanism.

## Chosen implementation

Use the complete native eframe portion of upstream
[egui #8631](https://github.com/emilk/egui/pull/8631),
[85de2e4a](https://github.com/emilk/egui/commit/85de2e4a1c92f53a432fedf2662df8b66b6cd89c).
The four modified eframe files apply to exact crates.io 0.36.2 without fuzz.
Wayland Glow registers pre_present_notify before present and uses a
nonblocking swap; compositor frame callbacks still provide pacing. A bounded
250 ms logic-only fallback is available when a compositor does not deliver
the requested redraw. X11 retains its original swap configuration.
This is not a global vblank environment workaround, nor a renderer switch.
Unrelated egui versions and the existing GUI geometry are unchanged.
The dependency has license and source provenance in its BACKPORT.md.

Separate backend correction: NixOS package manager and Hyprland desktop
version were absent in actual NNG/Protobuf About replies. Recognize NixOS
and colon-separated Hyprland desktop tokens, use the machine-readable
hyprctl version (with older tag fallback); keep unknown/malformed output
unknown. Existing serde_json version is declared as a runtime dependency
rather than previously build-only. Root dependency lock changes are only
eframe's source/checksum; the Magpie lock remains unchanged.

## Candidate gates

- Actual Rust 1.96.1 locked metadata, fmt in both workspaces, root Clippy
  with warnings denied: passed.
- Native root tests: 358 passed, 11 ignored. Backend release tests:
  128 passed, 1 ignored. Includes two Hyprland About unit tests and
  existing geometry/pixel assertions. No ignored tests counted as passed.
- Pinned Nix package built and installCheck completed. VM uses exact
  evaluated installed GUI and backend path.

- Exact NixOS VM candidate run exited 0 (552 seconds for the VM test script),
  reporting matrix_complete. Actual About IPC returned nixos,
  Nix 2.35.6+1, Hyprland 0.57.2 and wayland, matching live commands.
  Neither unknown metadata warning remained.
- Healthy control answered 8/8 pings and no dialog. Stopped control
  activated the real Hyprland ANR dialog, which cleared after resuming.
- All sixteen focused, unfocused, hidden and refocused phases passed;
  122 compositor samples found the expected mapped client, with no
  focus/workspace mismatch or ANR dialog. All four clients closed with exit 0.

| Renderer / protocol | Hidden pings / pongs | Dialog | Close |
|---|---:|---|---:|
| Glow / native Wayland | 9 / 9 | none | 0 |
| Glow / XWayland | n/a (X11 protocol) | none | 0 |
| WGPU / native Wayland | 8 / 8 | none | 0 |
| WGPU / XWayland | n/a (X11 protocol) | none | 0 |

An additional test starts the actual application with a 35-second
benchmark quit checked only in application logic. It switches to a
different workspace and does not restore focus. Both native Wayland
renderers exit voluntarily with code 0 while still hidden:

| Renderer | Hidden time | Frames (whole run) | Readings applied (whole run) | Ping / pong (whole run) |
|---|---:|---:|---:|---:|
| Glow | 23.77 s | 3 | 31 | 20 / 20 |
| WGPU | 25.95 s | 2 | 28 | 20 / 20 |

The hidden auto-close check shows continued application logic with no continuous
painting requirement. It does not measure real GPU frame-rate or input latency.
No physical GPU, physical NixOS/Hyprland, or arbitrary other compositor is
claimed. The original reporter's same-workspace focus case may have some other
cause; please test the fix on that hardware.

## Reproduce

From the repository root, after configuring Nix flakes:

    nix build .#nixos-hyprland-anr --print-build-logs --no-link

The opt-in test uses NixOS, Hyprland, software Mesa, an independent NNG
About probe and the actual packaged binaries, with no global VSync or
ANR suppression. The test scripts use the positive STOP control only in
the disposable guest. No KVM is required. Expect several minutes after
building the package and VM closure; this is intentionally not a mandatory
release CI job. The existing CI continues to test packages and distributions.
