#!/usr/bin/env python3
"""Check a bundle on a disposable Linux desktop or container, never against a native daemon."""

import argparse
import os
import shutil
import json
from pathlib import Path
import subprocess as sp
import sys
import time

app='io.github.taskmanager.TaskManager//stable'
env=os.environ.copy()
env['NO_AT_BRIDGE']='1'
env.pop('DISPLAY',None)
env.pop('WAYLAND_DISPLAY',None)
parser=argparse.ArgumentParser(description="Run in a fresh non-root test home with a private D-Bus session")
parser.add_argument("bundle", type=Path)
parser.add_argument("--gui", action="store_true", help="also open the actual UI on a private Xvfb server")
parser.add_argument("--hwmon-fixture", action="store_true", help="verify the matrix's readable and denied sensor fixture")
opts=parser.parse_args()
bundle=opts.bundle.resolve()
assert bundle.is_file()
assert os.geteuid() != 0
assert not any(Path(d,'missioncenter-magpie').is_file() for d in env['PATH'].split(':')), 'native daemon present'
def run(*args, **kw): return sp.run(args,env=env,check=True,text=True,**kw)
def output(*args): return run(*args,capture_output=True).stdout.strip()
installed=sp.run(['flatpak','--user','info',app],env=env,text=True,capture_output=True)
if installed.returncode==0:
    raise SystemExit('Existing user installation; use a fresh test home')

run('flatpak','--user','install','--noninteractive','--no-deps','--bundle',str(bundle))
location=Path(output('flatpak','--user','info','--show-location',app))
# This bundle does not split translation files into locale extensions. Check
# the unfiltered installation against the matching source checkout; do not
# silently accept a missing catalog as a locale-filtered installation.
run(sys.executable, str(Path(__file__).with_name("verify-locales.py")),
    str(location/'files/share/locale'))
run('bash', str(Path(__file__).with_name('verify-winit-notices.sh')),
    str(location/'files/share/licenses/taskmanager'))
daemon=str(location/'files/bin/missioncenter-magpie')
assert Path(daemon).is_file()
run(sys.executable, str(Path(__file__).with_name("verify-no-swap-helper.py")),
    '--root', str(location/'files'), str(location/'files/bin/taskmanager'), daemon)
args=['flatpak','run','--no-documents-portal','--no-a11y-bus']
# Test runtime visibility inside the installed application, not the host/SDK.
run(*args, '--command=sh', app, '-ec',
    'for library in /usr/lib/libXrandr.so.2 /usr/lib64/libXrandr.so.2 /usr/lib/*/libXrandr.so.2; do '
    '[ -r "$library" ] && exit 0; done; exit 1')
run(*args,'--command=flatpak-spawn',app,'--host','--watch-bus',daemon,'--test')
denied=sp.run([*args,'--no-talk-name=org.freedesktop.Flatpak','--command=flatpak-spawn',app,'--host','--watch-bus',daemon,'--test'],env=env,text=True,capture_output=True)
assert denied.returncode != 0, 'bridge should not work with permission removed'

def matching_processes():
    matches=set()
    for path in Path('/proc').glob('[0-9]*/exe'):
        try:
            if os.readlink(path)==daemon:
                matches.add(int(path.parent.name))
        except OSError:
            pass
    return matches

def processes_and_sensors():
    counts={}
    for key, pattern in {'temp':'temp*_input','fan':'fan*_input'}.items():
        paths=list(Path('/sys/class/hwmon').glob('hwmon*/'+pattern))
        readable=0
        for p in paths:
            try: int(p.read_text().strip()); readable+=1
            except (OSError,ValueError): pass
        counts[key+'_readable']=readable
    counts['proc_stat']=sum(os.access(x,os.R_OK) for x in Path('/proc').glob('[0-9]*/stat'))
    counts['dri_nodes']=len(list(Path('/dev/dri').glob('*D[0-9]*')))
    return counts

visible=processes_and_sensors()
bench=[]
with sp.Popen(['sleep','80'],env=env) as sentinel:
    try:
        for i in range(3):
            assert not matching_processes()
            dirname=f'current-matrix-{i}'
            data=Path.home()/'.var/app/io.github.taskmanager.TaskManager/data'/dirname
            with open(f'/tmp/matrix-{i}.log','w') as stream:
                p=sp.Popen([*args,app,'--dump-readings','5',f'/var/data/{dirname}'],stdout=stream,stderr=sp.STDOUT,env=env)
                try:
                    start=time.monotonic()
                    seen=False
                    while p.poll() is None and time.monotonic()-start<25:
                        seen |= bool(matching_processes())
                        time.sleep(.025)
                    if p.poll() is None or p.returncode != 0 or not seen:
                        sys.stderr.write(Path(f'/tmp/matrix-{i}.log').read_text()[-4000:])
                        raise RuntimeError(f'app capture failed: exited={p.poll()}, bundled_exe_seen={seen}')
                finally:
                    if p.poll() is None:
                        p.terminate()
                        try: p.wait(timeout=2)
                        except sp.TimeoutExpired: p.kill();p.wait()
            stop=time.monotonic()
            while matching_processes() and time.monotonic()-stop<3:
                time.sleep(.01)
            assert not matching_processes(), 'packaged daemon left running'
            stop_ms=(time.monotonic()-stop)*1000
            samples=sorted(data.glob('readings-*.json'))
            assert len(samples)==5, 'zero or partial captures must fail'
            last=json.loads(samples[-1].read_text())
            assert str(sentinel.pid) in last['running_processes'], 'daemon did not see outside-sandbox sentinel'
            assert len(last['cpu']['core_usage_percent']) > 0 and last['mem_info']['mem_total'] > 0
            assert not last['inventories_pending'], 'sample did not settle'
            assert last['network_unavailable'] and not last['process_users'] and last['hardware'] is None
            assert not last['process_cgroups'], 'sandbox procfs must not be joined to host PIDs'
            for sample in samples:
                reading=json.loads(sample.read_text())
                memory=reading['mem_info']
                # Preserve the three optional scalars from the same host IPC reply.
                expected={'gpu':memory['gpu_active'], 'gpu_pool':memory['gpu_reclaim'],
                          'zram':memory['zram_mem_used_verified']}
                assert reading['outside_memory']==expected, 'outside memory must come from host IPC'
                assert all(x is None or (type(x) is int and x>=0) for x in expected.values())
            if opts.hwmon_fixture:
                temps={r['temp_index']:r['input_millicelsius'] for r in last['temperatures']}
                fans={r['fan_index']:r['rpm'] for r in last['fans']}
                assert temps.get(1)==42125 and temps.get(2) is None, temps
                assert fans=={1:1170}, fans
            assert not list(data.parent.glob('magpie-*.ipc')), 'stale app IPC socket'
            metrics={k:len(last[k]) for k in ('running_processes','network_connections','gpus','fans','temperatures','disks_info','smart_data','system_services','user_services')}
            metrics.update(samples=len(samples),sentinel_seen=True,packaged_daemon=True,cleanup_ms=round(stop_ms,1),cpu_threads=len(last['cpu']['core_usage_percent']))
            metrics['outside_memory']=last['outside_memory']
            bench.append(metrics)
    finally:
        if sentinel.poll() is None: sentinel.terminate()
gui=None
if opts.gui:
    assert shutil.which('Xvfb'), 'Xvfb not installed'
    display=':93'
    sock=Path('/tmp/.X11-unix/X93')
    assert not sock.exists(), 'X server already exists'
    with open('/tmp/tm-xvfb.log','w') as stream:
        xv=sp.Popen(['Xvfb',display,'-screen','0','960x620x24','-noreset','-nolisten','tcp','-ac'],stdout=stream,stderr=sp.STDOUT,env=env)
        try:
            for i in range(50):
                if sock.is_socket() or xv.poll() is not None: break
                time.sleep(.1)
            assert sock.is_socket(), 'Xvfb did not initialize'
            desktop=env|{'DISPLAY':display, 'LIBGL_ALWAYS_SOFTWARE':'1'}
            runs=sp.run([*args,'--env=LIBGL_ALWAYS_SOFTWARE=1',app,'--synthetic','128','--no-config',
                         '--renderer','glow','--bench-seconds','3','--stats-file','/var/data/tm-gui-stats.txt'],
                        env=desktop,capture_output=True,text=True,timeout=22)
            if runs.returncode:
                raise RuntimeError(runs.stderr[-3500:])
            stats=(Path.home()/'.var/app/io.github.taskmanager.TaskManager/data/tm-gui-stats.txt').read_text()
            gui={k:int(v) for line in stats.splitlines() if '=' in line
                 for k,v in [line.split('=',1)] if k in ('frames','readings_applied')}
            assert gui['frames']>0 and gui['readings_applied']>0
        finally:
            if xv.poll() is None: xv.terminate();xv.wait(timeout=4)
# Do not leave private process fixtures behind even in a disposable test home.
for i in range(3):
    shutil.rmtree(Path.home()/'.var/app/io.github.taskmanager.TaskManager/data'/f'current-matrix-{i}')
print('MATRIX_RESULT',json.dumps({'visible':visible,'denied_without_bridge':True,'cycles':bench,'gui':gui},separators=(',',':')),flush=True)
