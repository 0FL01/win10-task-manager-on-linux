# winit 0.30.13 — local native geometry observations

This is the crates.io release winit 0.30.13 (Apache-2.0), original archive
SHA-256 `a6755fa58a9f8350bd1e472d4c3fcc25f824ec358933bba33306d0b63df5978d`,
upstream VCS revision `e9809ef54b18499bb4f2cac945719ecc2a61061b`. The original
normalized manifest, original package manifest, license, source tree, docs,
examples and VCS metadata are retained. The nested Cargo.lock is omitted
because the application's root lock is authoritative.

The local changes are limited to:

- A cached Wayland configure-state getter on WindowExtWayland. Existing SCTK
  `WindowConfigure` flags distinguish tiled/fullscreen/maximized and interactive
  resizing without protocol interception, new requests or unsafe Wayland
  hooks. Window geometry policy remains in Task Manager.
- X11 selects RandR through XCB but consumes events through Xlib. Without
  registering libXrandr's wire-to-event converters on that display,
  XPending/XNextEvent discard the notifications. A private Xorg dummy display
  control confirmed zero events with identical XCB selection and seven
  events per mode switch after XRRQueryExtension alone. Initialize the
  optional libXrandr decoder at Xlib display creation, retain it for the
  connection lifetime, and keep normal launch if the library is absent.
- The X11 RandR event processor originally handled only RRScreenChangeNotify
  despite selecting CRTC_CHANGE and OUTPUT_PROPERTY notifications. Handle
  RRNotify CRTC and output-connection changes too; select OUTPUT_CHANGE.
  Reuse the existing cache invalidation/DPI path. Geometry/scale/topology
  changes request a redraw even with unchanged DPI; unrelated property-only
  notifications do not trigger extra topology queries. X11 event subtype
  uses the Xlib RRNotify header only after matching the extension event type.

- X11's VisibilityNotify covers viewable windows, not the transition to
  unviewable on unmap. Forward a real own-window UnmapNotify as
  WindowEvent::Occluded(true), preserving the app-requested visibility and
  EWMH minimization states. Clear the separate map latch on a real visibility
  event, not MapNotify (an ancestor may remain unmapped). One redraw request
  wakes app logic; no recurring queries. Scope: explicit own-window unmap,
  confirmed on Openbox workspace switches/minimize; ancestor-only hiding or
  WM-specific offscreen placement is not inferred from desktop numbers.

- X11 reparenting WMs may unmap only an ancestor frame (confirmed i3).
  Register owned windows and selectively watch actual non-root ancestor
  StructureNotify events with reverse dependents and shared mask lifetime.
  Query authoritative child map_state only on topology/structure events;
  latch unviewable/unmapped until the next real child VisibilityNotify.
  No root subscription, desktop-number heuristic or periodic polling.
  Ancestor tracking is bounded and preserves unrelated event masks.

The root [patch.crates-io] makes every winit user share this single pinned
crate, including eframe and egui-winit. No dependency/kernel/compositor
upgrade. Remove this patch when equivalent upstream functionality is
available and passes the complete geometry, renderer and packaging matrix.
