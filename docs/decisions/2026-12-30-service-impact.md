# Question before a service takes others down (2026-12-30)

> Historical proposal by [imakiri](https://github.com/imakiri), submitted in [PR #23](https://github.com/0FL01/win10-task-manager-on-linux/pull/23). This is the original decision record, not the current implementation. The independently qualified standalone port uses an unconditional confirmation and a guarded manager protocol; see the [qualification contract](../goals/2027-01-01-pr23-service-impact.md).

**Problem.** Restarting `plasma-kwin_wayland.service` ended the whole desktop session: the programs
lost their windows, the new compositor took over the old `WAYLAND_DISPLAY`, started nested in itself
and hung, and the next login failed until it was stopped by hand. Nothing in the window warned of it.

**Decision.**
- Stop and Restart of a running service first find out what ends with it. The question appears only
  if there is something; other services are stopped at once as before.
- Units come from systemd: the running units reached through `RequiredBy`, `RequisiteOf`, `BoundBy`,
  `ConsistsOf` and `PropagatesStopTo`, and units with `StopWhenUnneeded` that nothing else needs.
  Without the last step the Plasma session is not found: the compositor is only bound to
  `plasma-workspace-wayland.target`, and the session hangs on `graphical-session.target`.
- Programs come from the kernel: `sock_diag` gives both ends of every Unix connection, so the other
  ends of the Wayland and X11 sockets that the processes of the service listen on are its clients.
  systemd alone does not know them.
- `display-manager.service` counts as the owner of every display: its session runs in another
  control group.
- The check runs on the gatherer thread and took 0.04-0.1 s here (20 programs, 29 units).
- An impact that could not be read is asked about too: unknown is not none.

**Rejected.**
- A list of dangerous service names: it would miss other desktops and go out of date.
- Restarting the compositor without losing the windows: programs are connected to it directly, and
  only those that can connect again survive.
- A button that logs out: every desktop does it in its own way, the text advises it instead.

**Limits.**
- Not checked in Flatpak, which sees neither the units nor the sockets of the host.
- Only clients whose `/proc/PID/fd` is readable are named: processes of other users and those with
  capabilities are missing.
- Only display sockets are followed, not sound or D-Bus.
