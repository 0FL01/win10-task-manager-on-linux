# Historical Flatpak builder files

These files belong to the old opt-in GitLab Flatpak jobs. They are **not**
inputs to the Flatpak bundles published on GitHub Releases. In particular,
the older Ubuntu/Alpine chroots, libdrm and eudev show what that recipe used
to build, not what the published package ships.

The maintained x86_64 release builds from the CI Debian package using
[`support/ci/build-flatpak.sh`](../support/ci/build-flatpak.sh) and the
[`flatpak-runtime.version`](../support/ci/flatpak-runtime.version) pin. The
historical recipe references a spawner source that is no longer in the tree.
The legacy GitLab jobs and their optional ARM configuration have not been
migrated or validated by the GitHub release project.
