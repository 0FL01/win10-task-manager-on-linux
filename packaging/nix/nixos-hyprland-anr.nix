{ pkgs, taskmanager }:
let
  probe = pkgs.writeText "tm-hypr-anr-probe.py" (builtins.readFile ./hyprland-anr-probe.py);
  ipcProbe = pkgs.writeText "tm-ipc-probe.py" (builtins.readFile ./hyprland-anr-ipc.py);
  nngLib = "${pkgs.lib.getLib pkgs.nng}/lib/libnng.so";
  lua = pkgs.writeText "hyprland.lua" ''
    hl.monitor({ output = "", mode = "1024x768@60", position = "auto", scale = 1 })
    hl.config({ misc = { disable_hyprland_logo = true, enable_anr_dialog = true, force_default_wallpaper = 0 }, animations = { enabled = false }, input = { follow_mouse = 0 }, debug = { disable_logs = false, disable_time = false } })
    hl.on("hyprland.start", function ()
      hl.exec_cmd("sleep 10; TM_IPC_PROBE=${ipcProbe} TM_NNG_LIB=${nngLib} ${pkgs.python3}/bin/python3 ${probe} > /home/tester/tm-anr-probe.log 2>&1")
    end)
  '';
in pkgs.testers.runNixOSTest {
  name = "taskmanager-hyprland-anr-candidate";
  requiredFeatures.kvm = false;
  globalTimeout = 30 * 60;
  nodes.machine = { ... }: {
    documentation.enable = false;
    virtualisation.memorySize = 4096;
    virtualisation.cores = 3;
    virtualisation.restrictNetwork = true;
    virtualisation.useNixStoreImage = true;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    hardware.graphics.enable = true;
    users.users.tester = { isNormalUser = true; uid = 1000; createHome = true; extraGroups = [ "video" "render" ]; };
    services.getty.autologinUser = "tester";
    programs.hyprland.enable = true;
    programs.hyprland.xwayland.enable = true;
    environment.systemPackages = with pkgs; [ taskmanager foot hyprland-guiutils python3 mesa-demos wayland-utils nix ];
    environment.variables = { LIBGL_ALWAYS_SOFTWARE = "1"; XDG_CURRENT_DESKTOP = "Hyprland"; };
    programs.bash.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ]; then
        mkdir -p "$HOME/.config/hypr"
        cp ${lua} "$HOME/.config/hypr/hyprland.lua"
        exec start-hyprland > "$HOME/hypr-session.log" 2>&1
      fi
    '';
  };
  testScript = ''
    start_all()
    machine.wait_for_unit("multi-user.target")
    try:
        machine.wait_until_succeeds("test -S /run/user/1000/wayland-1 || test -S /run/user/1000/wayland-0", timeout=180)
        machine.wait_until_succeeds("test -s /home/tester/tm-anr-probe.log", timeout=180)
        machine.wait_until_succeeds("test -e /home/tester/.cache/tm-anr-probe/finished", timeout=1200)
        machine.succeed("grep -q 'matrix_complete' /home/tester/tm-anr-probe.log")
    finally:
        print(machine.execute("tail -200 /home/tester/tm-anr-probe.log"))
        print(machine.execute("tail -80 /home/tester/hypr-session.log"))
        print(machine.execute("for f in /run/user/1000/hypr/*/hyprland.log; do test ! -f \"$f\" || grep -Ei \"anr|dialog|pong|ping|error\" \"$f\" | tail -100; tail -50 \"$f\"; done"))
        print(machine.execute("ls -l /dev/dri /run/user/1000 2>/dev/null"))
        print(machine.execute("journalctl -b -u getty@tty1.service --no-pager -n 40"))
  '';
}
