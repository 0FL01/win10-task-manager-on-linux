# Nix GitHub archive / app-rummage input (#16)

[Reporter log](https://github.com/0FL01/win10-task-manager-on-linux/issues/16#issuecomment-8086130646).

## Reproduction

A clean Nix 2.36.1 disposable Linux container fetched the v1.2.81 commit
`c6e85816552e6b373ff0421f932046cad2ee6712` using `github:` and `git+https`.
The following command failed, just like the reporter's unpinned invocation:

```sh
nix profile add --profile /tmp/baseline-profile \
  github:0FL01/win10-task-manager-on-linux/c6e85816552e6b373ff0421f932046cad2ee6712
```

The `github:` source path was `/nix/store/xc8i2w990pr6kbi6lipkm1h95gcjxj9h-source`
and the failed Magpie derivation was
`/nix/store/4xr6xq5k8kbs4v3v62wd4a0wly8mz84n-taskmanager-magpie-1.2.0+c6e8581.drv`:
exact matches to the report. Cargo exited 101 while reading the absent
`platform-linux/crates/app-rummage/Cargo.toml`. The explicit
`git+https://...&submodules=1` fetch at the same commit included the manifest.
This is the GitHub archive fetcher's submodule omission, not a Cargo workspace
layout bug. `inputs.self.submodules=true` did not populate this archive.

## Fix and invariant

Keep the original native Git submodule and its revision. Model app-rummage as a
separate non-flake input, pinned to `26b93b8c6f0de6912f0a17022f7ece76bad87612`
in `flake.lock`. Its NAR hash
`sha256-q+8Ey76qL4QFHW9ivWQnq1bBKyJ8N94NPqflvdf/1EA=` matched both the
Git-with-submodules source tree and a native checkout's `git archive HEAD`.
No code or Cargo lockfile changed. Magpie copies that exact source into the
path dependency before offline Cargo starts. Normalize the root source to omit
the submodule and its parent only when the parent would be empty, so fetch
routes are not accidentally treated as different builds. The first prototype
exposed this empty-parent difference on Nix 2.27.1; the parent filter and
explicit mkdir address it without excluding unrelated sibling crates.

## Acceptance / regression contract

- CI compares locked app-rummage revision and NAR contents to the native
  Gitlink and clean submodule archive; a mismatched pin fails rather than
  silently building different code.
- Both the `github:` archive and prior explicit Git/submodules route must
  resolve to the same application derivation as the checkout. The archive
  test verifies app-rummage is absent from the outer source.
- Clean profiles using direct pinned URLs, `nix run`, existing six NVTOP input
  negative controls, installed ABI/asset tests, real IPC, and both software
  renderers (synthetic/live) remain required in the Nix CI gate. The existing
  non-Nix checks and native packaging publication gates remain required.
- Local Nix 2.36.1 compilation and 2.27.1 evaluation target an isolated virtual
  environment. A physical NixOS/Hyprland desktop is not available to the
  maintainer. The separate focus-loss "Application not responding" symptom
  is not established by this packaging reproduction and is not fixed by this
  source-fetch change. Do not equate software rendering with that user's
  compositor, GPU or session configuration.

## Local qualification (NC Lab, December 26)

- Nix 2.27.1 and 2.36.1 evaluation: local checkout and explicit Git submodule
  fetch resolve to identical derivations after normalizing the empty parent.
  The actual Git archive of the staged source, with no app-rummage manifest,
  also normalized to the exact same root NAR as the native checkout.
- Final local Nix 2.36.1 full compilation, clean profile installation and
  `nix run -- --help` succeeded in the disposable container (16m14s end to
  end; sandbox disabled only in this container). All six NVTOP input-contract
  negative tests passed. Installed ABI, desktop assets, hardware database and
  locale checks passed. Real IPC returned 4/4 snapshots with both live process
  and desktop app fixture observed in all four. Glow/WGPU synthetic and live
  software-renderer cases passed 4/4.
- Native Rust 1.96.1 locked all-target workspace Clippy, both workspace format
  checks, Python CI/helper suites (34 and 27 cases, 1 and 5 skips), workflow
  YAML and shell syntax passed. No source or dependency change beyond Nix
  packaging and its validation.

The hosted CI must still verify the actual remote `github:` and explicit Git
URLs on the exact committed revision, with the Nix sandbox enabled, prior to
publication. The local run is not a physical GPU/Hyprland focus-loss test.

## Release eligibility follow-up

The first main workflow for `669b783` completed 10/10 jobs but deliberately
skipped publishing: its release-input predicate ignored Nix packaging changes,
so the latest tag still referred to the broken archive fetch. Reproduced
`release_inputs_changed(v1.2.81, 669b783)` returning false, even though
`flake.nix`, `flake.lock` and `packaging/nix/package.nix` changed. These three
source distribution inputs now count for release eligibility; Nix CI/VM test
changes alone still do not. New tests cover add/change/revert/remove of each
input, and test-only changes. Before the predicate fix, all three positive
subtests failed; afterwards the complete suite passes and the real tag-to-fix
diff reports release needed. No tag is overwritten and no asset checks are
bypassed.
