# Opt-in NixOS integration test. The normal flake checks deliberately avoid
# booting a VM; package builds and the Ubuntu/Nix runtime check are separate.
{ pkgs, taskmanager }:

let
  verify = pkgs.writeText "verify-taskmanager-nix.sh" (builtins.readFile ../../support/ci/verify-nix.sh);
  runSmoke = pkgs.writeShellScript "taskmanager-nixos-smoke" ''
    set -euo pipefail
    test "$(id -u)" != 0
    test "$(readlink -f "$(command -v taskmanager)")" = "$(readlink -f ${taskmanager}/bin/taskmanager)"

    # Use the VM's own NixOS graphics closure rather than the development
    # shell or host environment. Force software drivers, not physical GPU
    # access. Both paths are asserted; no silent synthetic-render fallback.
    test -d /run/opengl-driver/lib/dri
    export LIBGL_DRIVERS_PATH=/run/opengl-driver/lib/dri
    shopt -s nullglob
    vulkan=(/run/opengl-driver/share/vulkan/icd.d/lvp_icd*.json)
    test "''${#vulkan[@]}" = 1
    export VK_DRIVER_FILES="''${vulkan[0]}"
    export VK_ICD_FILENAMES="$VK_DRIVER_FILES"
    egl=(/run/opengl-driver/share/glvnd/egl_vendor.d/*mesa*.json)
    test "''${#egl[@]}" = 1
    export __EGL_VENDOR_LIBRARY_FILENAMES="''${egl[0]}"

    # The system profile resolves to the actual installed package. The
    # system profile does not link every internal share directory (hw.db in
    # particular); verify the resolved package root instead of fabricating
    # those links or injecting a data-directory override.
    exec ${pkgs.bash}/bin/bash ${verify} ${taskmanager}
  '';
in
pkgs.testers.runNixOSTest {
  name = "taskmanager-nixos-smoke";

  # GitHub Linux runners and NC Lab are not guaranteed to expose /dev/kvm.
  # The test driver permits QEMU TCG software execution if KVM is unavailable.
  requiredFeatures.kvm = false;
  globalTimeout = 15 * 60;

  nodes.machine = { ... }: {
    # The guest exercises runtime behavior only. Avoid pulling irrelevant
    # documentation outputs (the locked Python HTML manual fails in Sphinx).
    documentation.enable = false;
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    virtualisation.restrictNetwork = true;
    # Give the guest an isolated read-only store image, never the entire
    # builder's store. This costs temporary disk space but avoids relying on
    # any incidental host package to satisfy application dependencies.
    virtualisation.useNixStoreImage = true;
    # The script is called by the test driver instead of a system service;
    # explicitly include its closure in the guest's isolated store image.
    virtualisation.additionalPaths = [ runSmoke ];

    hardware.graphics.enable = true;
    users.users.tester = {
      isNormalUser = true;
      createHome = true;
    };

    environment.systemPackages = [
      taskmanager
      pkgs.bash
      pkgs.binutils
      pkgs.coreutils
      pkgs.dbus
      pkgs.desktop-file-utils
      pkgs.gawk
      pkgs.python3
      pkgs.util-linux
      pkgs.xvfb-run
    ];
  };

  testScript = ''
    machine.start()
    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("test -d /run/opengl-driver/lib/dri")
    # Do not exercise the optional root helper/systemd service. This test
    # proves normal-user package launch, IPC and software-rendering only.
    print(machine.succeed(
        "runuser -u tester -- env -i HOME=/home/tester "
        "PATH=/run/current-system/sw/bin LANG=C.UTF-8 "
        "${runSmoke}"
    ))
  '';
}
