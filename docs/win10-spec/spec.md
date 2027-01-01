# Win10 Task Manager look — clean-room visual specification

Memory accounting (own design): `docs/memory-preview.md` defines In use as
`MemTotal - MemAvailable` consistently across the sidebar, graph, statistics and table header.
The physical composition is separate and includes cache in its non-free total.
Only labels/accounting change; measured geometry and colours remain unchanged.

Sidebar identities (own design): every device uses the existing three lines for
type, model/identity, current readings. CPU and RAM gain model lines, network combines
send/receive on its final line, battery groups list their device models. Mixed RAM
part numbers show Mixed modules. When no part numbers are reported for a complete,
uniform LPDDR inventory, use its technology and common manufacturer if known.
Otherwise incomplete identity shows Unknown, never an arbitrary single stick. Full unelided identity/readings are available on hover. The existing
two-line (60 px) / three-line (66 px) row sizing rule is preserved; CPU, RAM and
battery groups now normally use three lines. Fonts and colours remain unchanged.
For SMC-derived CPU/GPU temperatures the hover text identifies the hottest sensor
by label, reading and hwmon channel. Partial GPU coverage remains visible in the
sidebar status, with its explanation on hover alongside sensor details.

Memory capacity (own design): the top-right model line contains the
installed capacity, or OS-managed capacity when the installed total is unknown,
followed by ` · ` and the reported package/technology, e.g. `32 GiB · DIMM DDR4`.
SODIMM is displayed as SO-DIMM; LPDDR uses its reported type without guessing an X
suffix or a removable package. Different populated types are separated by ` / `.
Hovering it shows both totals and their difference with the firmware/early-kernel
reservation explanation, using the standard tooltip and existing text-copy feedback.

Authored from measurements of local reference screenshots (`tools/measure_refs.py`, references are
**not** in the repository). This document contains only facts — sizes, positions, colours, font
sizes — and our own design decisions where the references show nothing. Implementation must use
this document, never the screenshots.

## Coordinate system
- Canonical frame: the whole window **1030×705 px at 96 DPI**. All coordinates below are in this
  frame (the Processes reference crop). Column 0, rows 0–1 and row 704 are window frame/desktop in
  the reference; we paint a 1 px own-colour border on all four edges and never probe the edges.
- Reference crops differ: Performance is shifted +1 px in x, Services +1 px in x and +2 px in y
  (`measure_refs.py` prints raw values); every value below is already normalised to the canonical
  frame.
- Window size: 1030×705 by default; minimum 760×540 (own: the smallest size at which the
  Performance page lays out without overlaps; compact mode 300×240). Settings from older versions
  are migrated once (`Config::migrate_layout`): smaller stored sizes reset to 1030×705, CPU graph
  per logical processor without the bottom graph.
- Interface state is saved and restored (own): column widths and order (header drag; the Name
  column stays first; drop marker 3 px `#0078d7`), sorting of all three lists, collapsed groups
  and expanded apps, Always on top, Fewer details, Paused, device list width, selected tab and
  device. "Remember sorting" / "Remember column order" are on by default (settings migration v2).
- Texts that do not fit are shortened with "…" (own); overflowing Performance key/value rows
  remain available through a scrolling "More details…" popup (not on Memory, see below).
- Scaling: all values are logical points; at other DPI multiply by `pixels_per_point` and snap
  1 px lines to physical pixels. Arrows (sorting, expanders, scroll bars, GPU engine selectors) go
  through `paint::chevron` and `paint::triangle`: whole physical pixels, both arms equal (own).

## Themes and additional metadata (own design, not measured)

- View → Theme: Light (default), Dark, System; System follows live desktop changes. Light keeps
  every measured colour. Dark keeps geometry/fonts, uses `#202020` surfaces, `#f0f0f0` text,
  `#aaaaaa` labels, `#293e4c` hover, `#284c66` selection, `#65b6ef` links and `#a9c8ef` headings.
  Neutral borders/surfaces map to `#292929`, `#3d3d3d`, `#555555`, `#858585`, `#b0b0b0` by original
  brightness. Heat cells use brown/gold shades (`palette.rs`); device hues are preserved.
  Dark graphs use a `#202020` background, 12% device-hue fill and 30% grid against that background,
  with line/border colour 75% original hue and 25% white.
  Close hover/pressed keeps its red surface and `#ffffff` glyph in both themes: the glyph is ink,
  not the white surface role that becomes `#202020` in Dark.
- System is last by default in Performance. Its sidebar mini-graph slot contains an own-drawn
  monitor outline, without invented history. The main page reuses title origin, 12 px label/value
  text, 18 px row pitch, graph-top origin and standard scrollbar; group headings use heading colour.
  Label widths are capped at half the available width; values start 12 px after the label column.
  The monitor uses the existing 60 px sidebar graph slot: screen inset 8 px horizontally,
  top inset 6 px, bottom inset 10 px; the base is inset 20 px, 4 px above the slot bottom.
- Left-click a metadata value copies the full value. A 1 px hover-border-colour outline lasts
  650 ms; the tooltip says "Copied". Hover otherwise shows full text and "Click to copy".
- The Performance overflow link is 100×17 px, 1 px above the page bottom. Its metadata popup
  scrolls at a maximum height of 360 px and uses the existing menu frame/typography.
- Options contains Keyboard Shortcuts (Ctrl+Shift+Esc; optional Ctrl+Alt+Delete) and Extended
  hardware monitoring. Pending items are disabled. Hardware access opens a status modal with
  progress/result; errors remain visible. "Install hardware monitoring service…" invokes permanent
  installation through authorization; the status modal also offers "Install service…". It explains
  temporary versus persistent access, without terminal setup instructions.
- Options → Language picker (own design): the common modal dialog (see [Dialogs](#dialogs)) with
  full-width search, bordered listbox and an always-reserved 14-point scrollbar at the right;
  contiguous ≥24-point rows are full-width selection targets, wrapping labels when needed.
  Eleven standard rows at rest, fewer in a small viewport, with the same bounded list height
  when filtered; a capped scrollable notice cannot cover the Close button. A choice applies at once.
  Use the existing light/dark palette and the script-specific picker font families.
- Performance metadata (own design): where a CPU has no nominal speed, show the
  highest hardware policy maximum as Maximum frequency instead of labelling it Base Speed.
  The nominal/maximum frequency remains a frequency even when current-frequency data
  is unavailable and the collector reports BogoMIPS. The clock graph uses only the
  current source's unit; source changes discard only the old clock history.
  Wireless shows the primary channel and current receive/transmit PHY rates (decimal
  Mbps) separately from the traffic graph and the access point's advertised ceiling.
- Memory places compact vertical slot outlines beside Speed/Slots used/Form factor/Type,
  or directly below that metadata column when horizontal room is limited, without moving graphs.
  Own geometry: 52 px cells, 10 px gap, 18 px section heading above the stats label line.
  Module outlines are 28 px wide; their height spans from In use through the bottom stat value
  (compression details remain in the separate Swap block). DIMM/SO-DIMM use eight/four schematic chips at this shared
  display height, not physical scale. On-board chips use a centered square package up to
  40 px wide, with five leads per edge and a pin-one mark (own design). Explicit DIMM
  and CAMM packaging takes priority over LPDDR. A known SoC peak rate is labelled
  as Peak transfer rate if firmware has no module speed. When Apple DCS reports an estimate,
  show Current speed (≈, MT/s) before the static speed. Missing samples omit the
  current row. Memory shows all its rows in one column, without More details: speed, slots, form
  factor, type, MCLK and `Outside OS-managed RAM` (installed RAM minus OS-managed RAM, includes
  firmware reservations and early kernel allocations; omitted if installed size is unknown). The footer grows
  for all available facts, and long labels can be elided with a full-text hover. Other clocks,
  voltage, gear, error counters and a failed module query are in the tooltip of the capacity heading.
  The values stand right after the labels when two module slots would not fit beside them otherwise.
  If two slots (74 px) do not fit at least 16 px right of the values, one row of slots stands under
  the facts and the page scrolls to it.
  Labels use 12 px body text and occupy 38 px below each drawing,
  with name/volume cap tops at +7/+23 px. Drawings reserve 14 px of their previous height for the
  larger labels, preserving graph/statistics geometry and avoiding clipping. The area scrolls for large
  inventories. Short slot suffixes (A1, B2) are shown; hover retains full firmware names.
  Drawings resemble parallel physical slots but do not claim measured motherboard placement.
  Empty slots use label-colour outlines and neutral `#e1e1e1` fill; installed modules use Memory colours. Clicking an
  occupied slot automatically reads SPD and opens the module metadata in the common dialog
  frame, including unmatched EEPROM choices. There is no separate Read SPD button.

## Typography (Segoe UI metrics; we ship Open Sans, own choice, see below)
Own design: the bundled Open Sans variable font at its original width 100 (wider than Segoe UI;
width 90 would match its advances); weights Regular 400, Light 300, Semilight 350, Semibold 600.
Cap tops stay where the spec puts them: the row-to-cap offsets at scale 1 are measured on Open
Sans (12 px 3, 16 px 5, 28 px 10, 18 px 7, 11 px 4, 20 px 7, 15 px 5); at other scales the cap top
is placed on the physical pixel row of the spec value from the laid-out baseline and the hinted
cap height (1462/2048 em). Its rows are taller (12 px: 16 instead
of 14) and wider (~9 %); tabs grow with their labels, so the tab probes use the Open Sans tab
edges (Processes 3–71, Performance 71–154, Details 154–208, Services 208–263).
| role | size px | weight | colour |
|---|---|---|---|
| body / table cells / menu / tabs / title / footer / key-value | 12 (cap height 9) | Regular | `#000000` |
| Processes header column names | 12 | Regular | `#4c607a` |
| Processes header summary % | 16 (digit height 11) | Regular | `#000000` |
| Performance page title ("CPU") | 28 (cap 20) | Light | `#000000` |
| Performance device model (right) | 18 (cap 13) | Regular | `#000000` |
| Performance graph caption / scale | 11 (cap 8) | Regular | `#707070` |
| Performance stat labels, key labels | 12 | Regular | `#707070` |
| Performance stat values | 20 (digit height 14) | Regular | `#000000` |
| Performance device list name | 15 | Regular | `#000000` |
| Performance device list sub-lines | 12 | Regular | `#000000` |
| links | 12 | Regular | `#0066cc` |
| disabled button text | 12 | Regular | `#838383` (own value) |

Text placement rule: `cap top` values below; for a 12 px font the cap top is ≈ 3 px below the line top.

## Window chrome
- Resize hit targets (own): 4 px border strips; each corner extends 16 px along both adjacent
  borders as an L-shaped target, without covering interior caption buttons. Native resize starts
  on primary press and releases egui's local drag immediately; the compositor owns the gesture
  and may consume its mouse release. Cursor feedback follows the actual border under the pointer.
- Outer border 1 px. Own design: `#7a7a7a` (the reference shows only the desktop behind a
  translucent border).
- Title bar: y 1–30 (30 px), background `#ffffff`.
  - No icon (none in the reference). Title text "Task Manager" (`mc_ui::APP_NAME`) at x 9, cap top y 11.
  - Caption buttons 46×30 each, from the right edge: close x 983–1028, maximize x 937–982,
    minimize x 891–936.
  - Glyphs black 1 px: minimize = horizontal line 10 px at y 16 (x 912–921); maximize = 10×10
    square outline (x 957–966, y 11–20); close = X 10×10 (x 1003–1012, y 11–20).
  - Hover (own design, Win10 behaviour): buttons `#e5e5e5`, close `#e81123` with white glyph;
    pressed `#cccccc` / `#f1707a`.
- Menu bar: y 31–49, background `#ffffff`.
  - Items "File", "Options", "View" with text at x 9, 41, 96, cap top y 37; each item is
    text width + 7 px padding left/right.
  - Hover/open (own design): `#e5f3ff` fill, `#cce8ff` border.
- Lines: `#f2f2f2` at y 50, `#f0f0f0` at y 51.
- Drop-down menus (own design): background `#f2f2f2`, 1 px border `#cccccc`, 2 px inner margin,
  shadow offset 2/2 blur 4 (black 19 %), item height 22, text at item left + 33, hover fill
  `#91c9f7`, disabled item hover `#e4e4e4`; a checked or selected item has a 22×22 `#91c9f7`
  square at the item's left edge with the mark centred at + 11 (measured on the reference
  context menu); submenus use the same rows, margins and frame, overlap the parent (their border
  5 px left of the parent's), and their parent item stays highlighted while open; separators `#d7d7d7` (7 px tall,
  from + 28), submenu
  chevron at right − 12, shortcuts right-aligned at right − 24. Width = widest item (text at
  + 33, then 40 px, or 32 px + shortcut + 24 px), minimum 200. Submenus open to the right of the
  parent (to the left near the window edge), first item level with the parent item.
- Unselected tab hover (own design): fill `#e5f3ff`.
- Always on top (own adaptation): while waiting for the compositor, or when unsupported,
  its check item is disabled using the existing menu colours; a tooltip explains pending
  or failed requests. The check mark reflects the last confirmed state, not the request.

## Tab strip
- y 52–76; bottom line `#d9d9d9` at y 76 across the window except under the selected tab.
- Natural (unselected) tab boundaries in the reference: 3, 65, 145, …, 308, 355, 407 — i.e.
  widths Processes 62, Performance 80, Details 47, Services 52. Rule: width = label advance + 12,
  label origin at left + 7; adjacent tabs share a 1 px border.
- Unselected tab: top border `#d9d9d9` at y 56, fill `#f0f0f0` y 57–75, 1 px `#d9d9d9`
  left/right borders, label cap top y 62.
- Selected tab: top border at y 54, fill `#ffffff` y 55–76 (covers the bottom line), borders
  extend 2 px left and right over the neighbours (first tab: left border at x 1; Details measured
  −1/+2), label cap top y 60.
- Our tabs: Processes, Performance, Details, Services (in this order) → natural boundaries
  3, 65, 145, 192, 244.
- Activation (own design, after the Win32 tab control; not measured): a tab is selected on the
  primary button press, not on release, and the same frame shows the new page with the strip
  already repainted. Presses on an open menu or dialog above the strip do not switch.

## Content frame
- Content starts at y 77. List views have a 1 px `#a0a0a0` frame line on top (Details/Services
  y 89) or under the header (Processes y 133).
- Footer: top line `#a0a0a0` at y 655, area y 656–703 (48 px), background `#ffffff`.
  Full Performance omits this stroke (user-approved correction); the footer/content anchor
  stays at `window.bottom() − 50`. Other tabs and compact mode retain the separator.
  - "Fewer details": circle 19×19 at x 9, y 670 (stroke `#999999`, our own glyph: circle with a
    chevron); text x 36, cap top y 675.
  - Right button "End task": x 939–1021, y 669–689 (83×21).
    - Enabled (own design, Win32 button): border `#adadad`, fill `#e1e1e1`, hover border
      `#0078d7` fill `#e5f1fb`.
    - Disabled: border `#bfbfbf`, fill `#cccccc`.
  - Links (Performance, Services): separator "|" after "Fewer details", 16 px icon, link text
    `#0066cc`; link text x ≈ 143.

### Dialogs
The layout follows public Windows 10 screenshots of "Create new task" and "Run"; parts marked own
are ours. Windows 10 has a grey strip (`#f0f0f0`, 61 high) under the buttons; we leave it out on
purpose, see `docs/decisions/2026-12-29-light-dialogs.md`.
- Use `win10::dialog::window`: opens centred, dragged by the title bar inside the main window
  (own; reopened, it is centred again), 377 wide (own), 1 px window outline, the title bar of the
  main window (white, 12 px title at x 9, close button only, red on hover).
- `win10::dialog::modal` is the same dialog, but the main window takes no input until it is closed;
  it is not dimmed and a click beside the dialog does not close it, as in Windows. At least 8 px
  stay free at the edges of a small main window; `dialog::scroll` lets long content scroll.
  The active modal is the sole input owner, including opening/closing passes; lower dialogs stay
  queued and hidden until it closes. Fatal errors and service confirmation take precedence over
  hardware/language status, other dialogs, and memory-module properties.
- Everything is `#ffffff` (own): body margin 11/14, button row 42 high without a separator.
- `dialog::button`: 86×24, 8 apart, right-aligned 13 from the edge; white with a 1 px `#cccccc`
  border (own), `#0078d7` for the default one (Enter); hover and press as in the footer. `dialog::text_field`: 23 px high, 1 px border, `#0078d7` with focus.
  Caret of every text field (`paint::text_edit`, own, not measured): 1 px, text colour, 15 px high, equal gaps above and below.
- "Create new task": application icon 32×32 left of the text, the field starts below the text.
- Create new task and process Properties are nonmodal: the main window remains usable.
  Keyboard shortcuts stay with the focused dialog, not the table behind it. Escape closes
  the focused nonmodal window; Escape/Enter in the main window do not dismiss Properties.
  The Properties Close button is accessible by keyboard. A new Escape press closes a
  dismissible modal; new Enter defaults only in the active, unfocused modal.
  Service Stop/Restart and eject Kill/Kill All require an explicit primary pointer click.
- Properties of a process, app or control group (own): icon 32×32 (48×48 for a service gear,
  the qualified atlas size) and name, then two groups under
  1 px `#e5e5e5` lines: identity and "Resource Usage". Grey labels, black values in one shared
  column, a click copies the value; a long command line wraps and scrolls above 120 px. One
  window: opening another row's properties replaces the content.
- "About Task Manager" (modal): application icon 32×32, name and version, then the license, Mission
  Center and the other projects in groups under 1 px lines, left-aligned.
- Extended hardware monitoring (modal): the status with a spinner while an operation runs, then
  the access and the permanent grant as grey labels with values and the buttons that change them,
  then the explanation in grey. "Install service…" is beside "Close", which Enter presses.
- Wider dialogs are for tables and file paths only (`dialog::ModalOptions`); a dialog that cannot be dismissed has
  no close button. Every dialog of the application uses this frame, not `egui::Modal` directly.

### Optional table search (own design, not measured)
- Full Processes and Services only. Hidden by default; Ctrl+F or View → Search opens it,
  Escape or Close closes it, and changing tabs discards the query. Compact mode is unchanged.
- Above the list, use a 30-point strip with 5 points of padding and a 260-point search field.
  The list moves down only while the strip is open; the tabs and footer do not move.
- Match names and displayed IDs without case sensitivity; Services also matches descriptions.
  Show context for matching processes in collapsed groups without changing saved expansion.
  When the Name column is wide enough, cap filtered indentation to reserve 96 points for text;
  deep matching rows must not become blank simply because search reveals their ancestors.
  Filtered process actions only target visible individual processes, not aggregate groups.

## Scroll bar (vertical, all list views)
- Width 15 px (x 1015–1029 incl. border column → track x 1015–1028).
- Track `#f0f0f0`; arrow buttons 17 px tall at each end with a `#606060` chevron (3 px tall,
  centred); thumb `#cdcdcd`, flush with the track width, minimum 17 px; hover thumb `#a6a6a6`
  (own design).

## Processes tab
- Header: y 77–132 (56 px), background `#ffffff`, bottom line `#a0a0a0` at y 133.
  - Column separators are 1 px vertical lines from y 92 to y 132 with a linear gradient `#e8e8e8`
    (y 92) → `#bbbbbb` (y 132).
  - Column boundaries (separator x): Name | 235 | CPU | 308 | Memory | 381 | Disk | 454 |
    Network | 527. Name 234 px wide (x 1–234), numeric columns 72 px.
  - Summary row (16 px, black, right-aligned, right padding 5 px): cap top y 96.
  - Name row (12 px, `#4c607a`, right-aligned in numeric columns, "Name" left at x 9): cap top
    y 117.
  - Sort indicator: 8×4 chevron `#6e6091` at column left + 9, top y 97 (Memory: x 318).
- Rows: height 28 px, first row y 134; no horizontal lines.
  - Expander chevron (right-pointing, 5×9, `#a6a6a6`) at x 11, row top + 9.
  - Process icon 16×16 at x 30, row top + 6.
  - Name text x 53, cap top row top + 9.
  - Numeric cells: right-aligned, right padding 5 px, cap top row top + 9.
- Heat cells (CPU, Memory, Disk, Network, GPU): fill the full cell (row height × column width
  without the separator), separator lines between heat cells `#ead5a0`.
  - value == 0 → `#fff4c4`; value > 0 (observed up to 1.4 % CPU, 108.9 MB) → `#f9eca8`.
  - Own design, higher levels by share of capacity: ≥ 5 % `#ffe48a`, ≥ 20 % `#ffd25a`,
    ≥ 50 % `#ffb63e`, ≥ 80 % `#ff9a3c`. Capacity: CPU % as is; memory/swap/GPU memory of their
    totals; disk relative to 100 MB/s; network relative to 100 Mbit/s.
  - Separators `#ead5a0` also left of the first heat column (x 235) and after the last (x 527).
- Columns: Name + visible numeric columns (measured CPU, Memory, Disk, Network; the default also
  shows GPU, dedicated GPU memory and GPU engine, own design; header context menu adds PID, Swap,
  total and shared GPU memory). Measured Name width 234 / numeric width 72, with own-design wider
  GPU columns. Resizable by dragging separators; preserve explicit saved widths and column choices.
  Clicking a header sorts (numeric columns start descending, Name ascending).
  Until the user picks a sort, the Processes list sorts by Memory descending (own design).
- Section "System (non-additive)" (own design), after Apps: the host row uses Performance memory
  and CPU totals and remains readable when expanded. Children are independent observations: sum of
  estimated process memory, unreclaimable slab, page tables, kernel stacks, per-CPU allocations,
  and optional host GPUActive, GPUReclaim and zram allocator counters. These rows are not a physical
  RAM partition. No inferred Other, per-process GPU RAM addition, privileged owner scan or global
  cache eviction; memory-only rows show dashes for unrelated columns.
  Missing optional counters omit the row; a measured zero is distinct from absence. The System
  warning remains visible with Group by type disabled. The host network rate uses the separate
  measured physical-interface rate, not per-PID TCP visibility. System rows do not target processes
  or expose process actions. Elided System names have a full-name tooltip.
- Double click on a numeric resource cell of a branch (own design): identifies the largest individual
  measured process, rather than the largest subtree. Reveals by stable key across updates; ordinary
  Name double click retains expansion behavior. Service/cgroup links require a verified main PID
  in the observed group's membership and the matching manager context, not a unit name alone.
- Name cell indent: + 22 px per tree level (expander, icon and text move together).
- Sections (own design except Apps): "Apps", each app with its associated process trees;
  "Control groups", the cgroup v2 tree from the root group, which is named after the machine,
  each group with its nested groups and, flat, its processes; and "Processes" instead of Windows'
  "Background processes", the process forest, including PID 1, kernel threads and roots whose
  parent is absent. Every observed process appears once in the Processes section; missing links,
  cycles and depth-limited branches cannot silently drop a process. The number in the title
  counts apps in the first section and processes in the others. The root control group and PID 1
  are expanded in the default configuration. A collapsed app or group shows the total of
  everything inside, an expanded one "—" in every usage column (its processes have rows of
  their own; a zero would read as a measurement). Groups without processes are not listed. Without any
  valid cgroup v2 memberships (including Flatpak), the Control groups section is absent; when
  membership is available for only some processes, the others appear in an "Unknown" subgroup.
  End task and Kill are not offered for control groups or PID 1 in these trees.
- Process rows with children (own design): collapsed, every value and heat colour is the total of
  the process and all its represented descendants; expanded, the process alone, its children
  following the same rule. Fully expanded, the Processes section is a plain process list with
  structure. Each GPU branch total counts a shared client once within that branch; sibling rows
  may share the same client and their GPU values are not additive. The sections are alternative,
  overlapping views of the same readings, not separate parts of one machine-wide total.
  Different Apps rows may also overlap when one matched app starts another; deduplication
  applies inside an app, not across distinct app identities.
  Siblings are sorted by the branch total in both states, so expanding a row does not move it.
  While searching, a process with no matching descendants shows its total, otherwise itself.
- Processes without an app icon get our own generic window glyph (16×16, 32×32 in Properties).
- Control groups that are not services get our own glyph: a block joined by lines with two blocks
  below it, fill `#ffe8a6`, 1 px border `#f0ae00` (`palette::CGROUP_FILL`, `CGROUP_BORDER`), the
  same in the dark theme, corners rounded by 1 px, a soft shadow 1 px down. At fractional scales
  equal parts get the same whole number of physical pixels. At tiny zoom below one physical
  pixel per logical grid step, use the direct generic fallback to keep the glyph within its box.
- Network column (own design, not a verified Windows multi-adapter algorithm): the summary is
  `100 × Σ(RX + TX) / Σ(link speed)` over connected or traffic-carrying physical interfaces
  (Wired, Wireless, WWAN, Bluetooth, InfiniBand). Idle disconnected interfaces and virtual
  duplicates are excluded. Link speed comes from sysfs Mbps for non-Wi-Fi devices and the current
  NetworkManager `Device.Wireless.Bitrate` in Kbit/s for Wi-Fi, not `AccessPoint.MaxBitrate`.
  Every participating interface must have a known positive speed and finite nonnegative rates;
  otherwise, or when there are no participating interfaces, the summary is "—", without alert
  colour. Known zero traffic is 0%. Round to an integer and clamp the displayed percentage to
  0–100% (own design: full-duplex RX + TX can exceed the one-direction link speed). The tooltip
  keeps the unclamped throughput, explains that utilisation is relative to the local link rather
  than the Internet plan, and explains missing speed data. Summaries too wide for 16 px fall back
  to 12 px. Per-process values remain rates from the gatherer's TCP socket counters
  (`mc-magpie::sockets`, no privileges: netlink sock_diag counters + `/proc/<pid>/fd`; loopback
  counted for the client side only; UDP and other users' processes not visible); the tooltip
  says so. If sock_diag is unavailable per-process cells show "—" and the tooltip explains why;
  the System host row can still show independently observed finite, nonnegative physical-interface rates.
- Header summary background (own design): none at normal load; the summary text turns `#c42b1c`
  when the column total ≥ 90 %.
- Selection (own design, Win32 list): fill `#cce8ff`, hover `#e5f3ff`.
- Group headers ("Apps (n)", "Control groups (n)", "Processes (n)"), own design: 12 px `#1e3287` at
  x 9, row height 28 px, no heat fill. View → Group by type off hides the ordinary headers
  (top-level rows flatten), but retains the unnumbered System (non-additive) scope warning.
- "Fewer details" (own design): window 400×380, no menu bar and tabs, list of apps from y 31
  (rows 24 px, icon at x 9, text at x 33), footer "More details" + End task.

## Performance tab
- Device list: x 1–211, separator `#d9d9d9` at x 212. Own: the separator can be dragged (hover/drag
  colour `#0078d7`, resize cursor) to widen the list; the page keeps ≥ 547 px and shifts right;
  the width is saved (`performance-sidebar-width`) when the drag ends.
  Own: virtual network adapters (Docker, bridges, veth, Multipass) are hidden by default;
  View → "Show virtual network adapters" (`performance-show-network-virtual`) shows them.
  - Items: 2 text lines → 60 px tall, 3 lines → 66 px tall; first item top y 89, no gaps
    (CPU 89, Memory 149, Disk 0 209, Disk 1 275, Ethernet 341).
  - Selected item fill `#d9d9d9` from x 5 to x 208, full item height.
  - Mini graph x 15–74 (60 px incl. border); height 40 (2-line items) or 46 (3-line items);
    top at item top + 10; 1 px border in the device colour, background `#ffffff`, fill/line as
    the big graph.
  - Text x 86: name 15 px cap top at item top + 11; sub-lines 12 px, line pitch 15 px.
- Device colours (border / line, fill):
  - CPU `#117dbb` / `#f1f6fa`;
  - Memory `#8b12ae` / `#f4f2f4`;
  - Disk `#4da60c` / `#eff7e9` (fill own value);
  - Network `#a54d05` / `#fcf3eb` (fill own value);
  - GPU `#117dbb` / `#f1f6fa` (own: same as CPU);
  - Cooling `#813d9c`, Battery `#3b8f4e` (own), fills at 7 % alpha over white.
- Page:
  - Title "CPU": x 238, cap top 103 (28 px Light).
  - Device model right-aligned to x 1004, cap top 111 (18 px).
  - Caption "% Utilization over 60 seconds" at x 241, cap top 138 (11 px `#707070`); "100%"
    right-aligned to x 1004.
- Graph area (CPU per-core grid, 2×2 example): cells x 241–620 and 625–1004, y 151–305 and
  310–465; gap 4 px between borders.
  - Each graph: 1 px border in the device colour, background `#ffffff`, fill device fill colour,
    line 1 px device colour (anti-aliased, blends into the fill). Own design: the line runs
    between the centres of the border pixels (0 % and the right edge lie on the border), the
    border is painted over it, and the fill under the line is clipped to the interior. At
    fractional scales the border edges snap to physical pixels and the border and line are
    `round(scale)` physical pixels thick; grid lines are placed in physical pixels with the same
    thickness.
  - Grid: device colour mixed into white at 16 % (CPU → `#d9eaf4`). Rows at
    `ceil(border_top + k·(border_bottom − border_top)/10)` (2×2 cell: y 167, 182, 198, 213, 228,
    244, 259, 275, 290). Vertical lines: own approximation, every interior width / 6 (10 s of
    60 s; the reference shows ≈ 64 px at 378 px), scrolling left with the data.
  - Fill is opaque and drawn under the grid; the line on top.
  - Grid of cells: cell k starts at `floor(k·(total + 4)/n)` and ends 4 px before the next one.
  - Single-graph pages use one cell x 241–1004, y 151–465.
  - Several graph panels (CPU bottom graph, swap) share the height; each
    further caption has its cap top 24 px below the previous graph, its graph 13 px lower.
  - Graph area ends 24 px above the statistics; statistics end 24 px above the footer boundary.
- Stat block (below graphs):
  - labels 12 px `#707070` cap top 494 / 545 / 596;
  - values 20 px black cap top 515 / 566 / 617;
  - columns x 240 / 313 (row 1), 240 / 310 / 372 (row 2), 240 (row 3).
- Statistic columns: next column x = previous x + max(label, value width) + 21. Own design
  instead of the measured per-value width: each statistic reserves a common numeric width
  template (numbers with a unit or fraction as at least four digits, unit prefix "M"), and columns are
  aligned across rows as a table (column k takes the widest entry of column k when the row fits),
  reducing movement of columns and the key/value block during ordinary numeric and unit changes.
  Larger digit counts and transitions between missing, numeric and localized textual values can
  still change their widths.
- Statistic legend: a statistic naming a graph series (Disk "Read speed" solid / "Write speed"
  dashed; Network "Send" dashed / "Receive" solid, as our graph draws them) has a bar in the
  device colour at the column x: 2 px wide, 40 px from the label cap top; dashed as 3 px dashes
  with 3 px gaps starting at the cap top. Label and value move 8 px right (ink at +9).
- Graph context menu (as in the reference): the device's own items, separator, "Graph summary
  view", "View ›" (the shown devices by sidebar heading, the current one selected; choosing one
  switches the page), separator, "Copy  Ctrl+C".
- Key/value block: labels x 442 (12 px `#707070`; or 24 px right of the statistics), values at
  label x + max(109, longest label + 12) (12 px black), rows cap top 494 + 18·n; rows that do not
  fit above the footer continue in a further column.
- Device list texts (own adaptation): CPU "percent speed (temperature)", memory
  "used/total (percent)" on one line. With the model/identity line, CPU and RAM use
  the existing three-line 66 px row (own design), rather than the reference's 60 px.
- Footer: "Fewer details" as Processes, then a 16 px own icon at x 120 and link
  "Open Resource Monitor"-style text (ours: none — no external tool; the slot stays empty).
  No horizontal separator in full Performance; footer controls and content retain their anchors.

### Consolidated batteries (own design, not measured Win10 material)

- All collected batteries share one sidebar/page key `battery`, heading **Batteries** and a
  device count. The hover text lists each model, current percentage and state; there is no
  averaged/total charge. The page exists only while at least one battery is present.
- Its sidebar graphic replaces the mini graph with one empty, neutral `LABEL` contour, not
  an illustrated collage or a live charge indicator. Overall size 40×22, centred in the
  existing 60×40/46 slot: a 36×22 body and a centred 4×8 right terminal. In local coordinates
  the body runs `(0,0)–(35,0)`, `(0,21)–(35,21)`, `(0,1)–(0,20)`; its right edge runs
  `(35,1)–(35,6)` and `(35,15)–(35,20)`. The connected terminal is
  `(35,7)–(39,7)–(39,14)–(35,14)`. No surrounding frame, gradient, charge fill or imported art.
- One live charge graph overlays independent, unfilled device lines on a fixed 0–100% axis.
  It uses the Battery frame/grid and the existing sample/grid clock. Unknown/missing charge
  is a gap, never zero; a newly discovered device starts with unknown past samples. A first
  isolated sample need not draw a line. Histories and assigned colours follow `(name,
  power_supply)`, not model text or enumeration order; removal/return starts fresh history.
- Original stroke pairs, Light / Dark, shared exactly by each line and its card indicator:
  `#3b8f4e/#74bd86`, `#117dbb/#49a8dc`, `#8b12ae/#ba65d3`, `#a54d05/#d2935d`,
  `#008b88/#56c3bf`, `#bb4c4c/#ee9191`, `#4da60c/#88c651`, `#813d9c/#b67bcc`.
  Surviving devices keep their assignment; the finite palette repeats beyond eight devices.
  Theme-only repaint changes the stroke/indicator ink without adding samples.
- Preserve the existing title/model/graph left/right anchors. The overview graph height is
  half the page viewport, rounded and clamped to 160–320 logical points, independent of the
  number of devices. Cards begin 24 points below it. Card minimum width 224, height 104,
  horizontal/vertical gap 12. Columns are `max(1, floor((usable_width + 12)/(224 + 12)))`,
  excluding the scrollbar lane. Thus 1030×705 with the default sidebar fits three columns;
  760×540 or a widened sidebar fits two. Smaller transient sizes fall back to one column.
- Cards: 12-point padding; 16×16 neutral glyph at the padded top-left; model/name starts
  10 points beyond the glyph, Body cap top 15 below card top. Percentage uses StatValue at
  cap top +42; state uses Body at +48, right-aligned. A 6-point-high, series-coloured square
  indicator starts at +80, with a two-point interior inset. Real zero reads `0%`; invalid
  current percentage reads `—` and has no filled indicator. Elision never changes full
  hover text or the accessible name. The ordinary flat separator outlines the card;
  selection uses the existing selection fill, focus the existing blue focus border.
- Small glyphs are purpose-drawn, not reduced sidebar art. Original 16×16 local paths:
  - Battery: body corners `(1,4),(12,4),(12,11),(1,11)`, with the right-edge opening
    connected to terminal `(12,6)–(14,6)–(14,9)–(12,9)`.
  - Mouse: `(6,1)–(9,1)–(12,4)–(12,11)–(9,14)–(6,14)–(3,11)–(3,4)–(6,1)`;
    button divider `(3,6)–(12,6)` and wheel `(8,2)–(8,5)`.
  - Headphones: band `(2,8)–(2,6)–(4,2)–(6,1)–(9,1)–(11,2)–(13,6)–(13,8)`;
    square cups `(1,7)–(4,13)` and `(11,7)–(14,13)`.
  - Other kinds: enclosure `(3,1)–(12,14)`, lower detail `(6,11)–(9,11)`.
  `BatteryType` selects battery/UPS, mouse, headset/headphones or the fallback; no model-name
  or Bluetooth assumption. Glyph origins snap locally to the physical grid; one logical
  pixel remains two physical pixels at 2×, consistent with existing UI geometry.
- The whole content flows vertically inside the page clip and its own scrollbar. Each card
  is one stable, named, focusable disclosure control: primary click/Space/Enter toggles its
  details, another card replaces them. Tab can reach and reveal overflowed cards. Card
  double-clicks remain card activations; graph/background double-click and Ctrl+M retain
  graph summary. Card right-click opens the existing group context menu without toggling.
- Details start 24 points below the grid: a Model-font heading in a 36-point block, optional
  existing power/weekly graphs at 120 points each, then the existing flowing statistic and
  metadata typography. Omit the duplicate recent percentage graph; retain other available
  information and full-value metadata Copy. Powering System is only for Bat/UPS, including
  valid **No**, never a peripheral label. Details start closed; a missing selected child
  closes them. Graph summary contains only the common charge graph. Ctrl+C/context-menu
  Copy concatenate every named child's existing summary, not only the expanded one.
- Legacy per-device sidebar order/selection become `battery`; an existing group position
  and Show/Hide override win. Otherwise inherit Hide only from a nonempty known legacy set
  whose every member was explicitly hidden. A visible group includes every current child.
  Removing the last child uses ordinary selection fallback; return does not steal selection.
  This is a saved-preference fold, not preservation of individual hidden cards.

### Consolidated cooling (own design, not measured Win10 material)

- Every hwmon fan and temperature channel shares one sidebar/page key `cooling`, heading
  **Cooling**. Sub-lines: `{spinning}/{total} fans · {n} sensors` (parts omitted when empty)
  and `Max {hottest °C} · {fastest RPM}`; the hover text names the hottest sensor and lists
  stopped fans. The page exists while at least one fan or sensor is present. Legacy per-fan
  keys `fan-<hwmon>-<index>` fold into `cooling` exactly like the battery migration
  (selection, first position, Show/Hide).
- Fans and temperatures are independent: a fan never shows a temperature, even when a
  `tempN` shares its channel number (the old pairing showed unrelated sensors).
- Sidebar graphic: the 16×16 card fan glyph at scale 2 (31×31), neutral `LABEL` ink, centred
  in the 60×40/46 slot. Glyph paths (local 16×16): frame `(1,0)–(14,0)`, `(1,15)–(14,15)`,
  `(0,1)–(0,14)`, `(15,1)–(15,14)`; hub `(6,6)–(9,9)`; four blades, each a triangle from a hub
  corner: `(9,6),(11,2),(13,4)`; `(9,9),(13,11),(11,13)`; `(6,9),(4,13),(2,11)`;
  `(6,6),(2,4),(4,2)`.
- Overview graph "Fan speed over …": one unfilled line per fan on one shared absolute RPM
  axis (no per-fan normalisation, PWM never stands in for RPM). The axis starts at
  1000 RPM and only grows, in 500 RPM steps, to the highest valid reading; the right caption
  shows it. Stopped (0 RPM) and unknown samples are gaps. A fan's colour is assigned the first
  time it spins and kept while it is present. Original Light/Dark pairs, shared by line and
  card legend: `#813d9c/#b67bcc`, `#117dbb/#49a8dc`, `#a54d05/#d2935d`, `#008b88/#56c3bf`,
  `#bb4c4c/#ee9191`, `#4da60c/#88c651`, `#8b12ae/#ba65d3`, `#3b8f4e/#74bd86`. Overview height
  38 % of the page, rounded and clamped to 160–260; no graph without fans.
- Flow below the graph (24 points gap): section heading (Model font, 32-point block), then
  per reporting device a chip header (Body `LABEL`, 24-point block, flat separator rule to the
  right) and its card grid (gap 12, columns as for batteries). Chip headers read
  `Motherboard · <driver>` for Super-I/O/board EC drivers (`nct*`, `it87*`, `f71*`, `w83*`,
  `asus*`, `gigabyte*`…), `CPU · <driver>` for `k10temp`/`coretemp`/`zenpower`,
  `<GPU name> · <driver>` when the hwmon device owns the DRM card (or PCI slot) of a GPU,
  `<model> · <driver>` when the device reports a model (NVMe), else the driver name.
  Order: motherboard, CPU, GPU, other devices with a model, the rest; then hwmon index.
- **Fans**: cards min width 224, height 96, 12-point padding; fan glyph and label (driver
  label, else `Fan N`) at cap top +15; a 16×3 series legend right-aligned on the label row;
  RPM in StatValue at +42 (`—` when unreadable); `PWM n%` Body `LABEL` right-aligned at +48;
  a 6-point legend bar at +74 showing PWM duty, otherwise RPM/reported maximum, otherwise
  none. Fans reporting a valid 0 RPM are collected after all groups behind one focusable
  disclosure row (28 points): chevron, `Stopped (N)` and the names in `LABEL`. Expanded, they
  show as dimmed cards (`LABEL` text and bar) grouped by device; the state is saved
  (`performance-cooling-stopped-expanded`). Unknown speed is not stopped.
- **Temperatures**: cards min width 152, height 64, 10-point padding: label (driver label,
  else `tempN`, unchanged) Body `LABEL` at +10, value StatValue at +28 (`0.0 °C` stays
  visible; unreadable or faulted is `—`). A 4-point bar at +52 shows the reading relative to
  the driver's critical, else high, limit, only when that limit is in (0, 200] °C. At/above
  high the bar and a right-aligned `High` use `#c27c0e` (dark `#e3a33d`); at/above critical
  `Critical` and the summary alert red.
- Fan glyph animation (View → **Animate fans**, `performance-animate-fans`, default on): the
  frame stays static and pixel-exact; the rotor (hub and blades, centre `(7.5,7.5)`) turns at
  `min(RPM / 60 / 20, 3)` revolutions per second — 1/20 of the real speed, capped well below
  the four-blade aliasing limit. Speed changes between readings ease exponentially (time
  constant 0.35 s); time is integrated per frame, so motion does not depend on the frame rate,
  and gaps longer than 0.1 s are clamped. Stopped and unknown fans do not turn. A stopping rotor
  slows to at least 0.2 rev/s and comes to rest exactly on a quarter turn, where the static
  glyph is pixel-exact again. The sidebar glyph follows the fastest fan. Paused updates stop
  the rotors this way; with the option off the glyphs are static. Frames are requested only
  while a visible rotor moves, paced by vsync (at most every 1/240 s without vsync); rotated
  strokes are anti-aliased.
- Cards are disclosure controls like battery cards. A selected card's details open below its
  own chip group: heading, a 120-point graph (fan: RPM plus dashed PWM; sensor: temperature),
  statistics and `Sensor:`/limit rows. Collapsing the stopped section closes a stopped fan's
  details. Graph summary shows only the overview; Copy concatenates every fan and sensor.

### Unix Performance parity (own adaptation, not historical pixel probes)

- Keep the 1030×705 default, 760×540 minimum and 211-point default device list; restored
  user window/list sizes are not reset. All sizes below are logical points and scale with DPI.
- Fractional scales (own design): 1 px lines, outlines and separators start on a physical pixel
  and are `round(scale)` physical pixels thick; filled areas and glyphs drawn pixel by pixel
  keep their exact edges, so they stay contiguous.
- Disk transfer rate is a 66-point strip; Active time receives the remaining graph height.
  Retain the three Unix statistic rows and existing metadata. At the default/minimum/tall
  (1030×785) sizes the upper graph is respectively 211/46/291 points high.
- Ordinary graph cells are hover-only, preserving page context menu and double-click ownership.
  Logical CPU labels use kernel CPU IDs and reported core type/package/core topology when
  available; historical fixtures without topology use array ordinals (CPU 0, CPU 1, ...).
  RAM/Disk graphs explain their metrics; graph summary retains these tooltips.
  These graph tooltips and composition tooltips anchor at the pointer, not the graph/bar corner,
  using egui's pointer-tooltip gap and edge fitting (own adaptation). Delay and click ownership
  are unchanged; existing GPU tile tooltips retain their behavior.
- Memory composition is always shown in the full page, after RAM and optional Swap graph and
  before the swap block, with a caption and a 52-point square bar. Segments use existing memory fill/line,
  Free stays white, boundaries are cumulative and zero-width segments have no artificial width.
- The disjoint draw order is Other / Cache / Shared / Buff / Free: Shared = Shmem, Buff = Buffers,
  Cache = max(Cached − Shmem, 0) + SReclaimable, Free = raw MemFree, Other = remainder.
  Reclaimable ZFS ARC adjusts availability, not Free. Free → Shared → Buff → Cache are limited to remaining
  MemTotal for inconsistent counters, with a tooltip note; zero total is unavailable.
  The non-free total differs from MemAvailable-based In use; the Cached card uses the same bounded Cache value.
  Every region tooltip explains its volume and includes all five values, including invisible ones.
- Swap block (own design): after composition, caption "Swap usage" with
  "used / total (percent%)" on the right (graph-caption style), a 20-point bar drawn like
  composition (memory fill for SwapTotal − SwapFree, white rest, 1 px memory line) and one
  18-point key/value row per active compression layer (label `#707070`, ratio and
  "stored in RAM-used RAM" black, cap 6 points below the row top; value column at
  max(109, longest label + 12), detail 12 points after the widest ratio).
  - Swap is logical slot usage and includes pages held in zram/zswap; it is not a third pool.
  - zram row: zram devices that are active swap areas in /proc/swaps; ratio =
    orig_data_size / mem_used_total, saved = orig_data_size − mem_used_total.
  - zswap row: ratio = Zswapped / Zswap; when zswap is disabled but the pool still holds
    pages, the row stays and its tooltip says the pool is draining.
  - A zero denominator shows "—". Rows need at least 1 MiB stored, so they do not flicker.
  - Visibility follows data, not flags: no swap (SwapTotal 0) → no caption, bar, rows or
    "Show Swap Usage" item; zram not used as swap and empty/disabled zswap take no row.
  - The statistics stay at the two Windows rows (In use/Available, Committed/Cached); swap and
    compression values left the statistics. Tooltips anchor at the pointer: the bar lists
    every swap area with used/size/priority, rows give stored/compressed/RAM used/saved.
- RAM/Swap graphs have a 52-point minimum. Only Memory scrolls its entire vertical page when
  its graphs/composition/swap block/statistics cannot fit, using the existing scrollbar.
  Sidebar/footer remain fixed; horizontal metadata rules are unchanged. At 760×540, the Swap
  graph plus a swap block with zram and zswap rows needs a 536-point virtual page and 123
  points of scroll. Device/summary transitions reset it. Graph-only summary omits composition
  and the swap block. CPU probes and GPU layout remain unchanged.

## GPU monitoring (own adaptation, not measured)

No GPU-page reference measurement is available. Reuse the existing CPU/GPU palette,
typefaces, grid and one-pixel paint helpers; the following geometry is our own adaptation:
- Processes default to GPU and GPU engine after Network. GPU engine width 140 px;
  optional dedicated/shared memory columns 180 px. Details keeps its measured six-column
  default; GPU, GPU engine and both memory columns are available through its header menu.
- Overflow scrolls header and rows together horizontally with the existing 15 px scrollbar
  style; keyboard/mouse horizontal step 72 px. Hidden columns retain widths and order.
- GPU Performance has one selected engine or a selectable 2×2 grid; caption band 18 px,
  minimum engine height 84 px, memory/auxiliary graph height 52 px, panel/info gaps 24 px.
  Engine selectors have an original painted 7×4 downward triangle, 4 px after the caption,
  7 px below the caption-band top; no font-dependent glyph or copied icon.
- Dedicated/shared memory have separate graphs. Statistics/metadata scroll vertically;
  compact graph summary has 12 px inset and no shell chrome. Ctrl+M, context menu or
  double-click toggles summary; its background can drag the window.
- GPU numbering is session-stable hardware identity, not sidebar order. Utilization is the
  busiest measured engine; group rows deduplicate shared clients before per-engine sums.
  Unknown/stale values are `—`, graph gaps are NaN, and partial counters show the plain
  value with the reason in the tooltip. NVML overall utilization is never mislabeled as 3D/Compute.
- The first GPU statistics row is Utilization, GPU temperature, GPU hotspot, VRAM temperature.
  Hotspot and VRAM temperature are independently omitted when unavailable or stale (an exception
  to the `—` rule); GPU temperature keeps its existing missing-value behavior. Whole statistics
  wrap with the existing width-aware flow. New temperatures use collection freshness, not the
  availability of utilization/process counters; they do not add graphs or sidebar values.
- Engine labels use the Windows names (3D, Copy, Compute, Video Encode, Video Decode). amdgpu
  engines that exist in the hardware (IP discovery) are listed before first use; from VCN 4 the
  driver runs encode and decode on one queue, shown as one "Video Encode/Decode" engine with that
  reason in its tooltip (own adaptation; Linux exposes no separate counters there).
- Frozen pixel probes keep their measured four-resource-column configuration. New GPU
  views are verified separately by real offscreen renders, not invented reference probes.

## Details tab
- Frame line `#a0a0a0` at y 89.
- Header y 90–113: single line, 12 px black, cap top y 97; sort chevron 7×4 `#595959` (darkest
  2 rows measured in Details, 4 in Services) centred over the sorted column at top y 90–92;
  separators 1 px `#e5e5e5` at x 146, 196, 713, 793, 833, 913, 1013.
- Columns: Name 1–146, PID 147–196, Status 197–713, User name 714–793, CPU 794–833, Memory
  834–913; 914–1013 empty (UAC is not implemented).
- Header labels at column left + 7 (Name: + 12); CPU header right-aligned with 6 px padding.
- Rows 19 px from y 114 (pitch 19); icon 16×16 at x 6, row top + 2; name text x 24; text cap top
  row top + 5; PID/Status/User at column left + 7; CPU and Memory right-aligned with 7 px
  padding; CPU as two digits ("06"), memory as "25,364 K" (KiB).
- Status (own mapping of Linux states): Running, Sleeping, Waiting (uninterruptible), Suspended
  (stopped/traced), Zombie, Unknown. User name from `/proc/<pid>/status` (real uid) and
  `/etc/passwd`, read by the gatherer thread; "N/A" when unavailable (e.g. Flatpak).

## Services tab
- Frame line `#a0a0a0` at y 89 (tab bottom line y 76 as everywhere).
- Header as Details (cap top y 97, chevron centred over the sorted column), separators at
  x 181, 231, 813, 913, 1013.
- Columns: Name 1–181, PID 182–231, Description 232–813, Status 814–913, Group 914–1013.
- Header labels at column left + 7 (Name: x 9).
- Rows 19 px from y 114; own lightweight single gear 16×16 at x 9, row top + 2; the expensive
  double-gear glyph remains in Processes and properties. Name text x 27; Description
  at column left + 6, Status left + 7, Group left + 6; cap top row top + 5.
- Footer: "Fewer details" only (own decision: no external service manager link).
- Status: Running / Failed / Stopped / Disabled; Group: the unit's Group= value. Until the user
  chooses a sort, order by status (Running, Stopped, Disabled, Failed); reverse for failed first.
- Context menu: Start, Stop, Restart, Details; Go to processes when a corresponding control group
  is verified (own design). The inverse Go to service action is available on linked process/group
  rows; selection and reveal use the service identity and current rows, not a saved position.
- Stop/Restart confirmation (own design): all destructive service controls show the exact unit and scope, a non-exhaustive dependency warning, and Cancel or an explicit action. Empty/unavailable inspection is still a warning. Escape, Enter and the close button cancel, a click beside the dialog does nothing; no default destructive action.

## Palette
| role | hex |
|---|---|
| window / content background | `#ffffff` |
| chrome lines under menu | `#f2f2f2`, `#f0f0f0` |
| tab border / list separators | `#d9d9d9` |
| unselected tab | `#f0f0f0` |
| list frame / retained footer separator (not full Performance) | `#a0a0a0` |
| header separator gradient | `#e8e8e8` → `#bbbbbb` |
| heat zero / low | `#fff4c4` / `#f9eca8` |
| heat cell separator | `#ead5a0` |
| scroll track / thumb / arrow | `#f0f0f0` / `#cdcdcd` / `#606060` |
| caption, labels | `#707070` |
| header names | `#4c607a` |
| links | `#0066cc` |
| graph grid | `#d9eaf4` |

## Probes
Machine-readable probes (canonical coordinates, expected colour, description) are in
`probes.json` next to this file. They cover only structural, data-independent pixels plus a few
data-dependent ones whose state is fixed by the synthetic test fixture (documented per probe).
