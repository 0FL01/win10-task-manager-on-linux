{
  description = "Task Manager for Linux (egui UI and native Magpie backend)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    self.submodules = true;
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      taskmanager = pkgs.callPackage ./packaging/nix/package.nix {
        src = self.outPath;
        revision = self.shortRev or self.dirtyShortRev or "source";
      };
    in
    {
      packages.${system} = {
        default = taskmanager;
        inherit taskmanager;
        nixos-smoke = import ./packaging/nix/nixos-smoke.nix { inherit pkgs taskmanager; };
      };
      checks.${system}.package = taskmanager;
      apps.${system} = {
        default = self.apps.${system}.taskmanager;
        taskmanager = {
          type = "app";
          program = "${taskmanager}/bin/taskmanager";
        };
      };
      devShells.${system}.smoke = pkgs.mkShell {
        packages = with pkgs; [ bash coreutils binutils python3 dbus xvfb-run desktop-file-utils mesa libglvnd vulkan-loader ];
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
}
