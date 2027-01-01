# Standalone service-action confirmation (PR #23)

## Objective

Prevent an accidental service Stop/Restart from terminating other applications
or the desktop session without a deliberate, target-specific confirmation. Keep
the service manager's normal authorization path, resource usage and package
support. A confirmation does **not** make stopping a compositor safe or repair
its restart behavior; log out and back in normally instead.

Baseline: main `db20e758b6f9e137e5935907762e27ed32904f87`.
Proposal: [imakiri's PR #23](https://github.com/0FL01/win10-task-manager-on-linux/pull/23) new commit `6c4b6296a1e12853e20975f866241ad177edd0cf`,
whose parent is the stacked #20/#21 branch. This standalone implementation
does not merge that stack or import any swap-in helper, GPU reclaim, default
Swap column or icon change.

## Root cause and decision

The original main's context menu, Service Details and keyboard shortcuts
forwarded the raw ID for Stop/Restart to the daemon without confirmation.
Systemd may propagate the job; desktop clients can lose their display
connection even if the manager knows of no dependency. Restart of an inactive
unit is also a start, and may stop conflicting units. The reported KDE
compositor hang is separate from the missing warning.

The proposal's selective confirmation misses the Flatpak path, cases when the
displayed row is stale/missing/inactive, and unreadable dependencies/clients.
The proposal also pairs systemctl replies positionally (aliases can repeat a
canonical unit), drops non-service/scope nodes and infers socket ownership
from pathname (a listener may be unlinked/rebound while old clients survive).
Do not use a partial graph as permission to act.

- All Stop/Restart ingress routes converge on the same confirmation, even with
  empty dependency results, unsupported package/manager or inactive service.
  The selected manager-qualified target is displayed. Escape, Enter, backdrop
  and Cancel leave the unit alone; a second command cannot replace a live
  question. Advisory inspection is nonblocking, one worker at a time, no idle
  polling. Missing or late evidence never sends the action.
- Native systemd evidence follows active units along reported RequiredBy,
  RequisiteOf, BoundBy, ConsistsOf and PropagatesStopTo relations; reports
  canonical identities including targets and sockets, rejects conflicts, handles
  aliases/cycles and marks inaccessible/malformed/missing evidence incomplete.
  The query has a two-second total deadline, unit bound, output cap and no
  escalation. No external socket or process scan, TCP parser change, or new
  privilege. Missing systemctl/timeout, non-systemd names, Flatpak and synthetic
  data are unknown rather than safe.
- Inspecting direct propagation is neither the complete systemd transaction nor
  an app-window inventory. StopWhenUnneeded/Upholds, conflicting units,
  namespace/permission-limited display clients and dynamically changing manager
  state are not attributed; those cases always receive the same generic warning.
  A restart can start an inactive unit. Do not promise affected-list exactness.
- On explicit confirm, recheck displayed target ID, scope, name, running state
  and MainPID. The daemon checks these against the **same locked service cache**
  that resolves the command, and rejects manager-ID collisions. A targeted live
  manager read also verifies scope/path, canonical unit name, stable ActiveState
  and MainPID before systemd dispatch. Missing/transitioning/unreadable properties
  reject rather than using the previous cached value. If an installed inactive
  Restart target was unloaded, LoadUnit loads its metadata (no start) for the
  same exact identity check. OpenRC checks the exact service existence, stable
  state flags and bounded regular PIDfile (or explicit absent option), without
  another runlevel enumeration. Missing/unreadable/invalid PIDfile information
  rejects; linked or non-regular configured PIDfiles are not followed. The
  selected cache and action-manager backend/scope must also agree. No atomicity
  with a later external change is implied. A distinct
  protobuf oneof tag ensures an older daemon cannot silently interpret the new
  guarded action as the old raw action; current daemon rejects legacy raw stop/
  restart. No action on missing expected identity. No promise of atomicity with
  external systemd state/InvocationID after validation.
- A dedicated NNG REQ socket disables timer and disconnect retransmits, has
  bounded send/receive, and never reconnects/retries an ambiguous action. Pending
  tokens distinguish advisory result and action acknowledgment. Expired queue
  requests are discarded; an unacknowledged request is reported as unknown, not
  automatically retried. Ack means the daemon accepted the validated command,
  not proof the external service completed the requested transition.

## Stale-cache negative control

The first guarded candidate `8608a2670d011423b4cd5fde420209698f5f842f`
still admitted externally changed units until the asynchronous cache refresh.
On a disposable systemd 257 stand, all 20 stale external Stop/Restart service
arms incorrectly delivered an additional command in both system and user
managers; all 6 stale external Stop socket/mount arms incorrectly reactivated
PID-less units. Fresh-list service mismatch controls rejected. These are
observed actions through the actual daemon NNG endpoint, not hypothetical
failures. The final live manager validation must reject the same stale arms
while preserving valid current-target and inactive Restart controls.

The targeted systemd live-check intermediate
`f7557f8bdbc980daa859da9d6c53f9f6b344ed9c` passed 112/112 actual daemon
NNG/systemd service and PID-less control arms, including all 26 stale red
cases (now rejected without action). All six alias/unloaded/removed-unit
cases passed: valid installed inactive units that GetUnit could no longer
find were loaded for identity validation and restarted; removed units
were rejected. The subsequent final candidate also fences OpenRC target
validation and mismatched manager/cache initialization and requires an
exact rerun. Identity validation is not a guarantee of transaction success
(for example, systemd may refuse the Restart of an active masked unit).

## OpenRC manager-selection negative control

On isolated Debian/OpenRC 0.56 with an ordinary system D-Bus and no systemd
manager owner, v1.2.118 returned success for four legacy Stop/Restart
requests without acting: the service cache correctly chose OpenRC, but
the action manager accepted a lazy systemd proxy and its operations reached
ServiceUnknown. Starting the daemon before the private D-Bus then bringing
up polkit produced four successful real legacy actions, isolating the
manager-selection error. Candidate `31e575d8bc5f1fc70e38916fef6e12e8c2370c01`
rejected the incompatible pair instead of falsely acknowledging it, but
valid ordinary OpenRC actions still could not run. Both constructors now
perform the same real, bounded systemd Version probe before choosing
the backend; missing manager/error falls back through the existing OpenRC
path. The kind/scope gate remains necessary for other selection differences.
Qualification must verify valid ordinary OpenRC with D-Bus and actual
stale/unknown rejection, not just the unusual no-bus startup control.

## Installed-package shortcut regression

On exact candidate `51fcec8` native x86-64 Debian, both Glow and WGPU
showed a selected sshd.service row but Ctrl+R did not open the warning.
The separate flat list owns selection; App::shortcuts still read
TableView::selected. Synthetic input tests reproduced both the missing
confirmation after a real row click and an action from an unrelated legacy
selection while no service was visible (0/2). The correction uses the
flat list selected key, its filtered projection and current source row,
requiring an unambiguous ID before emitting one command. Ctrl+E and Ctrl+R
match the running-row context menu (Stop and Restart), Ctrl+S starts an
inactive row, Ctrl+I opens the
selected service details. Search, compact view and other open dialogs
suppress these global service commands. Closing even a blank search
clears the flat-list selection. Process/Details shortcuts and the normal
inactive Restart in service properties retain their existing contract.
The same input gates pass after correction (2/2). The native package
also exposed that the preexisting undocumented Ctrl+X service alias was
never delivered as a raw X key: pinned egui-winit 0.36.2 emits exactly the
same Event::Cut for Ctrl+X and a dedicated Cut key. We do not give that
clipboard event a destructive meaning, and remove the unreachable raw-X
service alias rather than modifying the native integration or guessing at
its input origin. Ctrl+E remains Stop. The new input fixture exercises the
actual Cut/key-up/modifier sequence, dedicated Cut, synthesized X and Cut
inside the search text edit. The latter must remain a clipboard operation.
Exact installed-package retest remains required.

## Acceptance

- Demonstrate stop/restart impact on disposable system/user systemd units,
  including positive edges, inactive bridge, shared StopWhenUnneeded/Upholds,
  aliases, target/socket, conflicts and unrelated controls.
- Exercise UI command paths, cancellation, late/duplicate events, stale and
  ambiguous identity, absent manager data, legacy wire variants, and reply-loss
  retry suppression. No real host service is stopped by qualification.
- Run the pinned workspace/backend checks, catalog gate, package smoke and
  relevant performance checks on the final candidate. Keep exact logs, SHAs
  and limitations with the qualification report, and merge only after owner
  review.
