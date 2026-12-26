{
  description = "Task Manager for Linux (egui UI and native Magpie backend)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The github: fetcher exports an archive, not a recursive Git checkout.
    # Pin this native Git submodule as a separate non-flake source input.
    app-rummage = {
      url = "git+https://gitlab.com/mission-center-devs/app-detection.git?rev=26b93b8c6f0de6912f0a17022f7ece76bad87612";
      flake = false;
    };
  };

  outputs = { self, nixpkgs, app-rummage }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      # Always build the same pinned source, independent of how the root
      # flake was fetched (GitHub archive, Git checkout with/without submodules).
      magpieCrates = "${self.outPath}/subprojects/magpie/platform-linux/crates";
      source = pkgs.lib.cleanSourceWith {
        src = self.outPath;
        name = "source";
        # Git archives may omit the otherwise empty parent directory too.
        # Preserve any unrelated sibling crates if added in the future.
        filter = path: type:
          path != "${magpieCrates}/app-rummage"
          && !(path == magpieCrates && type == "directory"
            && builtins.all (name: name == "app-rummage") (builtins.attrNames (builtins.readDir path)));
      };
      taskmanager = pkgs.callPackage ./packaging/nix/package.nix {
        src = source;
        appRummageSrc = app-rummage.outPath;
        revision = self.shortRev or self.dirtyShortRev or "source";
      };
    in
    {
      packages.${system} = {
        default = taskmanager;
        inherit taskmanager;
        nixos-smoke = import ./packaging/nix/nixos-smoke.nix { inherit pkgs taskmanager; };
        nixos-hyprland-anr = import ./packaging/nix/nixos-hyprland-anr.nix { inherit pkgs taskmanager; };
        nixos-metrics = import ./packaging/nix/nixos-metrics.nix { inherit pkgs taskmanager; };
        nixos-metrics-minimal = import ./packaging/nix/nixos-metrics.nix {
          inherit pkgs taskmanager;
          withProviders = false;
        };
      };
      checks.${system}.package = taskmanager;
      apps.${system} = {
        default = self.apps.${system}.taskmanager;
        taskmanager = {
          type = "app";
          program = "${taskmanager}/bin/taskmanager";
        };
      };
      devShells.${system} = {
        # Maintenance-only tools. The existing lock pins GNU gettext 1.0,
        # which supports Rust extraction and validates rust-format entries.
        i18n = pkgs.mkShell {
          packages = [ pkgs.gettext (pkgs.python3.withPackages (ps: [ ps.polib ])) ];
          GETTEXTDATADIRS = "${pkgs.gettext}/share/gettext-${pkgs.gettext.version}";
        };
        smoke = pkgs.mkShell {
          packages = with pkgs; [ bash coreutils binutils python3 gettext dbus xvfb-run desktop-file-utils mesa libglvnd vulkan-loader ];
          # Test-only software-rendering settings. Never force these on end users.
          # GLVND on non-NixOS needs the Mesa vendor library directory, not just
          # DRI/ICD paths. The verifier applies this only to the GUI process.
          TM_NIX_SMOKE_MESA_LIB = "${pkgs.mesa}/lib";
          LIBGL_DRIVERS_PATH = "${pkgs.mesa}/lib/dri";
          __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
          VK_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
          VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
        };
      };
    };
}
