# Opt-in real installed-package telemetry regression, no physical GPU claim.
{ pkgs, taskmanager, withProviders ? true }:
let
  audit = pkgs.writeText "taskmanager-metrics-audit.py" (builtins.readFile ./nixos-metrics-audit.py);
in pkgs.testers.runNixOSTest {
  name = "taskmanager-nixos-metrics-${if withProviders then "providers" else "minimal"}";
  requiredFeatures.kvm = false;
  globalTimeout = 30 * 60;
  nodes.machine = { ... }: {
    documentation.enable = false;
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    virtualisation.restrictNetwork = true;
    virtualisation.vlans = [ 1 ];
    virtualisation.useNixStoreImage = true;
    virtualisation.emptyDiskImages = [ 512 ];
    virtualisation.additionalPaths = [ audit ];
    hardware.graphics.enable = true;
    services.udisks2.enable = withProviders;
    services.upower.enable = true;
    networking.networkmanager.enable = withProviders;
    networking.useDHCP = false;
    networking.firewall.enable = false;
    zramSwap.enable = true;
    zramSwap.memoryPercent = 25;
    users.users.tester = { isNormalUser = true; uid = 1000; createHome = true; };
    systemd.services.tm-metric-system = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.coreutils}/bin/sleep infinity"; };
    systemd.user.services.tm-metric-user = { wantedBy = [ "default.target" ]; serviceConfig.ExecStart = "${pkgs.coreutils}/bin/sleep infinity"; };
    environment.systemPackages = with pkgs; [ taskmanager python3 coreutils util-linux iproute2 iperf3 fio e2fsprogs dbus nix gawk gnugrep findutils dmidecode ] ++ lib.optionals withProviders [ networkmanager udisks ];
  };
  nodes.peer = { ... }: {
    documentation.enable = false;
    virtualisation.memorySize = 512;
    virtualisation.cores = 1;
    virtualisation.restrictNetwork = true;
    virtualisation.vlans = [ 1 ];
    virtualisation.useNixStoreImage = true;
    networking.useDHCP = false;
    networking.firewall.enable = false;
    environment.systemPackages = [ pkgs.iproute2 pkgs.iperf3 ];
  };
  testScript = ''
    failures: list[str] = []
    def run_audit(mode: str) -> None:
        rc, output = machine.execute(user_env + f" python3 ${audit} {mode} eth1 {disk} {system_pid} {user_pid}")
        print(output)
        if rc:
            failures.append(mode)

    start_all()
    machine.wait_for_unit("multi-user.target")
    peer.wait_for_unit("multi-user.target")
    machine.wait_for_unit("tm-metric-system.service")
    machine.succeed("loginctl enable-linger tester")
    machine.wait_for_unit("user@1000.service")
    machine.wait_until_succeeds("test -S /run/user/1000/bus")
    user_env = "runuser -u tester -- env -i HOME=/home/tester PATH=/run/current-system/sw/bin XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus XDG_DATA_DIRS=/run/current-system/sw/share LANG=C.UTF-8"
    machine.wait_until_succeeds(user_env + " systemctl --user is-active tm-metric-user.service")
    system_pid = machine.succeed("systemctl show -p MainPID --value tm-metric-system.service").strip()
    user_pid = machine.succeed(user_env + " systemctl --user show -p MainPID --value tm-metric-user.service").strip()
    disk = machine.succeed("lsblk -dn -b -o NAME,SIZE,TYPE | awk '$2==536870912 && $3==\"disk\" {print $1}'").strip()
    assert disk and len(disk.split()) == 1, disk
    machine.succeed(f"test -b /dev/{disk}; test -z \"$(lsblk -nr -o MOUNTPOINT /dev/{disk} | tr -d '[:space:]')\"; printf ',,L\\n' | sfdisk /dev/{disk}; udevadm settle")
    machine.wait_until_succeeds(f"test -b /dev/{disk}1")
    machine.succeed(f"mkfs.ext4 -q -L tm-witness /dev/{disk}1; mkdir -p /mnt/tm-metric; mount /dev/{disk}1 /mnt/tm-metric; chown tester /mnt/tm-metric; udevadm settle")
    print(machine.succeed("ip -br link; lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT; swapon --show"))
    print(peer.succeed("ip -br link"))
    machine.succeed("test -e /sys/class/net/eth1")
    peer.succeed("test -e /sys/class/net/eth1; ip link set eth1 up; ip addr replace 198.18.0.2/24 dev eth1; iperf3 -s -D")
    peer.wait_until_succeeds("ss -ltn | grep -q 5201")
    ${if withProviders then ''
    machine.wait_for_unit("NetworkManager.service")
    print(machine.succeed("nmcli device set eth1 managed yes; nmcli connection add type ethernet ifname eth1 con-name tm-metric ipv4.method manual ipv4.addresses 198.18.0.1/24 ipv6.method disabled; nmcli connection up tm-metric; nmcli -t -f DEVICE,TYPE,STATE device status"))
    print(machine.succeed("busctl call org.freedesktop.NetworkManager /org/freedesktop/NetworkManager org.freedesktop.NetworkManager GetDeviceByIpIface s eth1"))
    machine.wait_until_succeeds("udisksctl status >/dev/null")
    '' else ''
    machine.succeed("ip link set eth1 up; ip addr replace 198.18.0.1/24 dev eth1; ! systemctl is-active --quiet NetworkManager.service; ! systemctl is-active --quiet udisks2.service")
    print(machine.execute("busctl --system --no-pager list | grep -E 'NetworkManager|UDisks2'"))
    ''}
    print(machine.succeed("ip -j address show dev eth1; iperf3 -c 198.18.0.2 -t 2 -b 8M"))
    run_audit("full")
    ${if withProviders then ''
    # Exercise bounded failure of the actual metadata provider while the kernel
    # continues receiving TCP traffic. Only the private test VM's service is stopped.
    nm_pid = machine.succeed("systemctl show -p MainPID --value NetworkManager.service").strip()
    assert nm_pid.isdigit() and int(nm_pid) > 1, nm_pid
    machine.succeed("systemctl kill --signal=STOP --kill-whom=main NetworkManager.service")
    try:
        machine.wait_until_succeeds(f"grep -E '^State:.*T [(]stopped[)]' /proc/{nm_pid}/status")
        print(machine.succeed("iperf3 -c 198.18.0.2 -t 2 -b 8M"))
        run_audit("stalled")
    finally:
        machine.succeed("systemctl kill --signal=CONT --kill-whom=main NetworkManager.service")
    machine.wait_until_succeeds("nmcli -t -f DEVICE,TYPE,STATE device status")
    # Active NM with an explicitly unmanaged kernel Ethernet device: this
    # catches per-interface metadata gating independently of global NM absence.
    machine.succeed("nmcli device set eth1 managed no; ip link set eth1 up; ip addr replace 198.18.0.1/24 dev eth1")
    print(machine.succeed("nmcli -t -f DEVICE,TYPE,STATE device status; iperf3 -c 198.18.0.2 -t 2 -b 8M"))
    print(machine.execute("busctl call org.freedesktop.NetworkManager /org/freedesktop/NetworkManager org.freedesktop.NetworkManager GetDeviceByIpIface s eth1"))
    run_audit("unmanaged")
    machine.succeed("systemctl stop NetworkManager.service; systemctl mask --runtime NetworkManager.service; ip link set eth1 up; ip addr replace 198.18.0.1/24 dev eth1; ! systemctl is-active --quiet NetworkManager.service")
    print(machine.succeed("iperf3 -c 198.18.0.2 -t 2 -b 8M"))
    run_audit("plain")
    '' else ""}
    assert not failures, f"telemetry regression failures: {failures}"
  '';
}
