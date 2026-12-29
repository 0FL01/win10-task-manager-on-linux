{ lib
, stdenv
, rustPlatform
, src
, appRummageSrc
, revision
, fetchurl
, pkg-config
, cmake
, patch
, patchelf
, gettext
, python3
, desktop-file-utils
, addDriverRunpath
, systemdMinimal
, openssl
, dbus
, libdrm
, libgbm
, libglvnd
, vulkan-loader
, libx11
, libxcursor
, libxi
, libxcb
, libxkbcommon
, libxrandr
, libxinerama
, wayland
}:
let
  manifest = builtins.fromTOML (builtins.readFile "${src}/Cargo.toml");
  # Release builds stamp a CI run number into Cargo.toml. A source build instead
  # identifies its workspace version and exact source revision.
  version = "${manifest.workspace.package.version}+${revision}";
  magpieSrc = "${src}/subprojects/magpie";
  nvtopManifest = builtins.fromJSON (builtins.readFile "${magpieSrc}/platform-linux/3rdparty/nvtop/nvtop.json");
  nvtopArchive = fetchurl {
    url = nvtopManifest.source-url;
    sha256 = nvtopManifest.source-hash;
  };
  # Build the two independent Cargo workspaces using their own lock files and
  # registry/git source replacement configurations. Keep Cargo feature choices
  # (e.g. bundled SQLite and NNG) unchanged from the native release build.
  common = {
    nativeBuildInputs = [ pkg-config cmake patch patchelf addDriverRunpath ];
    dontUseCmakeConfigure = true;
    dontCargoUseSystemLibs = true;
    # Full workspace/renderer tests and installed-package GUI E2E run in CI.
    doCheck = false;
  };
  target = "target/${stdenv.hostPlatform.rust.rustcTarget}/release";
  graphics = [ libglvnd libdrm vulkan-loader ];
  magpieRunpath = lib.makeLibraryPath ([ systemdMinimal libgbm ] ++ graphics);
  guiRunpath = lib.makeLibraryPath (graphics ++ [ libx11 libxcursor libxi libxcb libxkbcommon libxrandr libxinerama wayland ]);
  driverRunpath = "${addDriverRunpath.driverLink}/lib";
  magpie = rustPlatform.buildRustPackage (common // {
    pname = "taskmanager-magpie";
    inherit version;
    src = magpieSrc;
    nativeBuildInputs = common.nativeBuildInputs ++ [ python3 ];
    cargoLock = {
      lockFile = "${magpieSrc}/Cargo.lock";
      outputHashes."upower_dbus-0.3.2" = "sha256-1yVIL3SQnOEtTHoLiZgBH21holNxcOuToyQ+QdvqoBg=";
    };
    cargoBuildFlags = [ "--locked" "-p" "magpie" ];
    buildInputs = [ libdrm libgbm systemdMinimal openssl dbus ] ++ graphics;
    env.MC_NVTOP_ARCHIVE = nvtopArchive;
    # Resolve udevadm from this package's dependencies on NixOS and other
    # hosts, without globally replacing the user's runtime PATH.
    postPatch = ''
      # Cargo's path dependency must exist before its offline build starts.
      # The root flake source intentionally excludes the Git submodule.
      test -s "${appRummageSrc}/Cargo.toml"
      test ! -e platform-linux/crates/app-rummage
      mkdir -p platform-linux/crates
      cp -R "${appRummageSrc}" platform-linux/crates/app-rummage
      test -s platform-linux/crates/app-rummage/Cargo.toml
      substituteInPlace platform-linux/src/memory.rs \
        --replace-fail 'Command::new("udevadm")' 'Command::new("${lib.getExe' systemdMinimal "udevadm"}")'
    '';
    installPhase = ''
      runHook preInstall
      install -Dm755 ${target}/magpie "$out/bin/magpie"
      runHook postInstall
    '';
    postBuild = ''
      # Cargo 1.100 moved build-script binaries into per-package out/
      # directories and changed the executable spelling. Match the exact
      # old and new layouts; never skip or silently pick an ambiguous test.
      mapfile -t scripts < <(find target -xtype f -executable \
        \( -path '*/build/magpie-platform-linux-*/build-script-build' \
        -o -path '*/build/magpie-platform-linux/*/out/build_script_build' \) -print)
      if [ "''${#scripts[@]}" != 1 ]; then
        printf 'Expected exactly one Magpie build script; found %s\n' "''${#scripts[@]}" >&2
        find target -path '*build/magpie-platform-linux*' -type f -executable -print >&2
        exit 1
      fi
      printf 'Testing Magpie build-script input contract: %s\n' "''${scripts[0]}"
      bash ${src}/support/ci/verify-nvtop-inputs.sh "''${scripts[0]}" platform-linux ${nvtopArchive}
    '';
  });
in
rustPlatform.buildRustPackage (common // {
  pname = "taskmanager";
  inherit src version;
  cargoLock.lockFile = "${src}/Cargo.lock";
  nativeBuildInputs = common.nativeBuildInputs ++ [ gettext python3 desktop-file-utils ];
  buildInputs = [ openssl dbus libx11 libxcursor libxi libxcb libxkbcommon libxrandr libxinerama wayland ] ++ graphics;
  cargoBuildFlags = [ "--locked" "-p" "taskmanager-app" "-p" "xtask" ];
  env.MC_LOCALEDIR = "${placeholder "out"}/share/locale";
  env.MC_SWAP_PYTHON = "${python3}/bin/python3";
  installPhase = ''
    runHook preInstall
    install -Dm755 ${target}/taskmanager "$out/bin/taskmanager"
    # Both real ELFs must be siblings. The native client resolves the daemon
    # relative to current_exe; wrapper-renamed or symlinked ELFs break that
    # lookup, app identity, and the named daemon's GPU ABI --test contract.
    install -Dm755 ${magpie}/bin/magpie "$out/bin/missioncenter-magpie"
    ${target}/xtask install --prefix "$out" --data-only
    mkdir -p "$out/share/missioncenter" "$out/lib/taskmanager/gpu"
    hwdb=subprojects/magpie/platform-linux/hwdb
    python3 "$hwdb/generate_hwdb.py" --output "$out/share/missioncenter" \
      "$hwdb/20-pci-vendor-model.hwdb" "$hwdb/20-usb-vendor-model.hwdb"
    # Use immutable Nix store dependencies rather than copying and rewriting
    # distro-specific libraries. Retain the application's named ABI self-test.
    ln -s ${lib.getLib libdrm}/lib/libdrm.so.2 "$out/lib/taskmanager/gpu/"
    ln -s ${lib.getLib libdrm}/lib/libdrm_amdgpu.so.1 "$out/lib/taskmanager/gpu/"
    ln -s ${lib.getLib systemdMinimal}/lib/libudev.so.1 "$out/lib/taskmanager/gpu/"
    install -Dm644 COPYING "$out/share/licenses/taskmanager/COPYING"
    runHook postInstall
  '';
  postFixup = ''
    # GUI graphics libraries are loaded by name with dlopen. Keep driver
    # resolution scoped to this executable, not the environment of host tools.
    patchelf --add-rpath '${guiRunpath}' "$out/bin/taskmanager"
    addDriverRunpath "$out/bin/taskmanager"
    # The final fixup phase can strip unused RPATHs from the copied daemon.
    # Restore runtime dlopen locations here, after that phase, not in the
    # intermediate Magpie derivation.
    patchelf --add-rpath '${magpieRunpath}' "$out/bin/missioncenter-magpie"
    addDriverRunpath "$out/bin/missioncenter-magpie"
  '';
  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    "$out/bin/missioncenter-magpie" --test
    assert_runpath() {
      local actual required
      actual=$(patchelf --print-rpath "$1")
      local -a required_paths
      IFS=: read -r -a required_paths <<< "$2"
      for required in "''${required_paths[@]}"; do
        case ":$actual:" in
          *":$required:"*) ;;
          *) echo "Missing runtime library path $required in $1" >&2; return 1 ;;
        esac
      done
    }
    assert_runpath "$out/bin/taskmanager" '${guiRunpath}:${driverRunpath}'
    # Winit dlopens libXrandr for native RandR registration; the driver path
    # check alone cannot prove this library exists in the runtime closure.
    test -s "${lib.getLib libxrandr}/lib/libXrandr.so.2"
    assert_runpath "$out/bin/missioncenter-magpie" '${magpieRunpath}:${driverRunpath}'
    desktop-file-validate "$out/share/applications/io.github.taskmanager.TaskManager.desktop"
    test -s "$out/share/missioncenter/hw.db"
    bash ${src}/support/ci/verify-winit-notices.sh "$out/share/licenses/taskmanager"
    runHook postInstallCheck
  '';
  passthru = { inherit magpie nvtopArchive appRummageSrc; };
  meta = {
    description = "Native Linux task manager with Windows-style tabs and Magpie telemetry";
    homepage = "https://github.com/0FL01/win10-task-manager-on-linux";
    license = [ lib.licenses.gpl3Plus lib.licenses.asl20 ];
    platforms = [ "x86_64-linux" ];
    mainProgram = "taskmanager";
  };
})
