#!/usr/bin/env python3
"""Run inside an isolated Hyprland session, as its normal local user."""
import collections, json, os, pathlib, re, shutil, signal, subprocess, sys, time, traceback

root=pathlib.Path.home()/".cache/tm-anr-probe"
root.mkdir(parents=True, exist_ok=True)
def report(label, **data):
    print("ANR_PROBE "+json.dumps(dict(label=label, **data),sort_keys=True),flush=True)
def ctl(*args, parse=False):
    for attempt in range(4):
        try:
            p=subprocess.run(["hyprctl", *args],capture_output=True,text=True,timeout=15)
            if not p.returncode:
                return json.loads(p.stdout) if parse else p.stdout.strip()
            error=f"{p.stdout} {p.stderr}"
            if "didn't respond in time" not in error and "Couldn't read" not in error:
                raise RuntimeError(f"hyprctl {args}: {error}")
        except subprocess.TimeoutExpired as e:
            error=str(e)
        # Read-only queries or idempotent focus dispatches can retry; close is never repeated.
        if args[0]=="dispatch" and "close(" in args[1]:
            break
        report("compositor_ipc_retry",args=args,attempt=attempt+1,error=error)
        time.sleep(1)
    raise RuntimeError(f"hyprctl {args}: {error}")
def clients(): return ctl("-j","clients",parse=True)
def watch(pid): return next((w for w in clients() if w.get("pid")==pid and w.get("mapped",True)),None)
def wait_for(fn, timeout=60):
    end=time.monotonic()+timeout
    while time.monotonic()<end:
        v=fn()
        if v:return v
        time.sleep(.8)
    raise RuntimeError("wait_for timed out")
def dispatch(s):
    out=ctl("dispatch",s)
    if out!="ok": raise RuntimeError(f"dispatch {s}: {out}")
def focus(w):
    dispatch('hl.dsp.focus({ window = "address:'+w["address"]+'" })')
def workspace(n):
    dispatch('hl.dsp.focus({ workspace = "'+str(n)+'" })')
def active():
    w=ctl("-j","activewindow",parse=True)
    return w.get("address"),w.get("pid")
def dialog_processes():
    result=[]
    # Only the disposable single-user guest's compositor/dialog processes.
    for entry in pathlib.Path("/proc").iterdir():
        if not entry.name.isdigit():continue
        try:
            cmd=(entry/"cmdline").read_bytes().split(b"\0")
            if cmd and any(pathlib.Path(os.fsdecode(a)).name in ("hyprland-dialog","hyprland-dialog-wrapped",".hyprland-dialog-wrapped") for a in cmd[:3] if a):
                result.append((int(entry.name),"hyprland-dialog","process"))
        except (OSError,ValueError):pass
    return result
def anr_dialogs():
    return [dict(pid=w.get("pid"),title=w.get("title"),klass=w.get("class"),workspace=w.get("workspace"))
      for w in clients() if "not responding" in w.get("title","").lower() or "hyprland-dialog" in w.get("class","").lower()] + dialog_processes()
def launch(name, argv, env):
    log=root/(name+".log")
    with log.open("w") as out:
        p=subprocess.Popen(argv,env=env,stdout=out,stderr=subprocess.STDOUT,start_new_session=True)
    return p,log
def end(p):
    if p.poll() is None:
        p.send_signal(signal.SIGCONT)
        p.terminate()
        try:p.wait(7)
        except subprocess.TimeoutExpired:p.kill();p.wait()
def trace(path):
    # WAYLAND_DEBUG client log timestamps are milliseconds; xdg_wm_base pings/pongs carry matching serials.
    ev=[]
    for line in path.read_text(errors="replace").splitlines():
        m=re.search(r"\[\s*([0-9]+(?::[0-9]+:[0-9]+)?(?:\.[0-9]+)?)\].*?xdg_wm_base[#@.]\d+\.(ping|pong)\((\d+)\)",line)
        if m:
            stamp=m[1]
            if ":" in stamp:
                h,minute,seconds=stamp.split(":")
                ms=(int(h)*3600+int(minute)*60+float(seconds))*1000
                if ev and ms < ev[-1][0]-12*3600*1000:ms+=24*3600*1000
            else:
                ms=float(stamp)
            ev.append((ms,m[2],int(m[3])))
    pending=collections.defaultdict(collections.deque)
    lat=[];pings=0;pongs=0;unmatched=0
    for t,d,serial in ev:
        if d=="ping":
            pings+=1;pending[serial].append(t)
        else:
            pongs+=1
            if pending[serial]:lat.append(t-pending[serial].popleft())
            else:unmatched+=1
    return dict(pings=pings,pongs=pongs,unanswered=sum(len(q) for q in pending.values()),
                unmatched_pongs=unmatched,max_latency_ms=round(max(lat),3) if lat else None,last_events=ev[-12:])
env=os.environ.copy()
env["LANG"]="C.UTF-8"
env["WAYLAND_DEBUG"]="client"
env["RUST_LOG"]="warn"
# Use software Vulkan/OpenGL driver on the VM. Do not mask ANR or alter client frame pacing.
env["LIBGL_ALWAYS_SOFTWARE"]="1"
def phase(name, p, log, secs, window, focus_expected=None, ws_expected=None):
    before=trace(log)
    dialogs=set()
    samples=0; matching=0; missing=0; wrong_focus=0; wrong_ws=0
    deadline=time.monotonic()+secs
    while time.monotonic()<deadline:
        if p.poll() is not None: raise RuntimeError(f"{name}: client exited {p.returncode}")
        wins=clients()
        target=next((w for w in wins if w.get("address")==window["address"]),None)
        samples+=1
        if target is None: missing+=1
        else: matching+=1
        for w in wins:
            title=w.get("title",""); klass=w.get("class","")
            if "not responding" in title.lower() or "hyprland-dialog" in klass.lower():
                dialogs.add((w.get("pid",0),title,klass))
        dialogs.update(dialog_processes())
        if focus_expected is not None and active()[0]!=focus_expected:wrong_focus+=1
        if ws_expected is not None and ctl("-j","activeworkspace",parse=True).get("id")!=ws_expected:wrong_ws+=1
        time.sleep(.8)
    after=trace(log)
    report(name, samples=samples, target_present=matching, missing=missing, wrong_focus=wrong_focus, wrong_workspace=wrong_ws,
       dialogs=list(dialogs), new_pings=after["pings"]-before["pings"],new_pongs=after["pongs"]-before["pongs"],trace=after)
    if name not in ("healthy_control","stopped_control"):
        assert not dialogs and samples>0 and missing==0 and wrong_focus==0 and wrong_ws==0, (name,list(dialogs),samples,missing,wrong_focus,wrong_ws)
        if name.endswith("-hidden") and "-wayland-" in name:
            dp=after["pings"]-before["pings"]
            dq=after["pongs"]-before["pongs"]
            assert dp>=2 and dp==dq and after["unanswered"]==0 and after["unmatched_pongs"]==0,(name,dp,dq,after)
    return dialogs

def main():
    report("environment",version=ctl("version"),version_json=ctl("-j","version",parse=True),wayland=env.get("WAYLAND_DISPLAY"),display=env.get("DISPLAY"),
         desktop=env.get("XDG_CURRENT_DESKTOP"), renderer=ctl("-j","monitors",parse=True))
    assert env.get("WAYLAND_DISPLAY") and env.get("XDG_RUNTIME_DIR")
    assert env.get("TM_IPC_PROBE") and env.get("TM_NNG_LIB")
    a=subprocess.run([sys.executable,env["TM_IPC_PROBE"],"--lib",env["TM_NNG_LIB"],"--about"],env=env,capture_output=True,text=True,timeout=90,check=True)
    records=[json.loads(line.removeprefix("IPC_PROBE ")) for line in a.stdout.splitlines() if line.startswith("IPC_PROBE ")]
    about=next(r for r in records if r["kind"]=="about")
    warnings=next(r["warnings"] for r in records if r["kind"]=="daemon_warning_summary")
    assert about["os_id"]=="nixos" and about["package_manager"]=="Nix",about
    assert about["package_manager_version"]==subprocess.check_output(["nix","--version"],text=True).split()[-1],about
    assert about["desktop"]=="Hyprland" and about["desktop_version"]==ctl("-j","version",parse=True)["version"],about
    assert about["windowing_system"]=="wayland",about
    assert not any("Unknown Package manager" in w or "Unknown DE" in w for w in warnings),warnings
    report("actual_about_ipc",about=about,warnings=warnings)
    enabled=ctl("-j","getoption","misc:enable_anr_dialog",parse=True)
    threshold=ctl("-j","getoption","misc:anr_missed_pings",parse=True)
    report("anr_settings",enabled=enabled,threshold=threshold,dialog_binary=shutil.which("hyprland-dialog"))
    assert shutil.which("hyprland-dialog"), "missing actual Hyprland dialog helper"
    assert enabled.get("bool",enabled.get("int")==1) is True, enabled
    secs=max(9,1.5*threshold.get("int",4)+4)
    p=None
    other=None
    try:
        # Positive and negative controls are our isolated guest's own foot process.
        p,plog=launch("control",["foot","--app-id=tm-anr-control","--title=ANR control"],env)
        pw=wait_for(lambda:watch(p.pid) if p.poll() is None else (_ for _ in ()).throw(RuntimeError(f"control exited {p.returncode}: {plog.read_text(errors="replace")[-2000:]}")),timeout=90)
        focus(pw); time.sleep(2)
        healthy=phase("healthy_control",p,plog,secs,pw,focus_expected=pw["address"])
        assert not healthy, healthy
        p.send_signal(signal.SIGSTOP)
        try:
            state=wait_for(lambda: next((line for line in pathlib.Path(f"/proc/{p.pid}/status").read_text().splitlines() if line.startswith("State:") and "(stopped)" in line),None),timeout=5)
            report("control_stopped",pid=p.pid,state=state)
            positive=phase("stopped_control",p,plog,max(25,secs+7),pw)
            assert positive, "ANR detector did not activate for STOP control"
        finally:
            p.send_signal(signal.SIGCONT)
        wait_for(lambda:not anr_dialogs(),timeout=30)
        report("control_resumed",trace=trace(plog),protocol_lines=[l for l in plog.read_text(errors="replace").splitlines() if re.search(r"xdg_wm_base[#@.]\d+\.(ping|pong)\(",l)][-15:])
        end(p);p=None
        other,olog=launch("focus-witness",["foot","--app-id=tm-focus-witness","--title=Focus witness"],env)
        ow=wait_for(lambda:watch(other.pid))
        for renderer in ("glow","wgpu"):
            for protocol in ("wayland","xwayland"):
                name=renderer+"-"+protocol
                appenv=env.copy()
                app_renderer=renderer
                assert "vblank_mode" not in appenv
                if protocol=="xwayland":
                    appenv.pop("WAYLAND_DISPLAY",None)
                    if not appenv.get("DISPLAY"):
                        raise RuntimeError("no XWayland DISPLAY")
                try:
                    workspace(1)
                    p,log=launch(name,["taskmanager","--no-config","--renderer",app_renderer,"--stats-file",str(root/(name+".json"))],appenv)
                    w=wait_for(lambda:watch(p.pid) if p.poll() is None else (_ for _ in ()).throw(RuntimeError(f"exited {p.returncode}")),timeout=90)
                    report(name+"-window",pid=w["pid"],address=w["address"],title=w.get("title"),xwayland=w.get("xwayland"),workspace=w.get("workspace"))
                    assert bool(w.get("xwayland"))==(protocol=="xwayland")
                    focus(w);time.sleep(2)
                    phase(name+"-focused",p,log,secs,w,focus_expected=w["address"],ws_expected=1)
                    focus(ow);time.sleep(.5)
                    phase(name+"-unfocused",p,log,secs,w,focus_expected=ow["address"],ws_expected=1)
                    workspace(2);time.sleep(.5)
                    dialogs=phase(name+"-hidden",p,log,secs,w,ws_expected=2)
                    workspace(1);focus(w);time.sleep(.5)
                    phase(name+"-refocused",p,log,secs,w,focus_expected=w["address"],ws_expected=1)
                    dispatch('hl.dsp.window.close({ window = "address:'+w["address"]+'" })')
                    try:p.wait(15)
                    except subprocess.TimeoutExpired:raise RuntimeError(name+" close timeout")
                    assert p.returncode==0,(name,p.returncode)
                    lines=log.read_text(errors="replace").splitlines()
                    warnings=[l for l in lines if "Unknown Package manager" in l or "Unknown DE" in l or "clipboard" in l.lower() or "non-existence source" in l]
                    report(name+"-exit",returncode=p.poll(),trace=trace(log),warnings=warnings[:30],tail="\n".join(lines[-25:]))
                except Exception as e:
                    report(name+"-failed",error=repr(e),tail=log.read_text(errors="replace")[-3500:] if 'log' in locals() else "")
                    raise
                finally:
                    if p is not None:end(p);p=None
        # A hidden client must continue App::logic, not just answer protocol pings.
        # Bench quit runs inside real Shell::logic, with no own timer.
        for renderer in ("glow","wgpu"):
            workspace(1)
            name="hidden-autoclose-"+renderer
            stats=root/(name+".json")
            started=time.monotonic()
            p,log=launch(name,["taskmanager","--no-config","--renderer",renderer,"--bench-seconds","35","--stats-file",str(stats)],env)
            w=wait_for(lambda:watch(p.pid),timeout=25)
            focus(w);time.sleep(1)
            workspace(2)
            hidden=time.monotonic()
            assert ctl("-j","activeworkspace",parse=True)["id"]==2
            assert hidden-started<23,(name,hidden-started)
            dialogs=set()
            samples=0
            while p.poll() is None and time.monotonic()-started<60:
                assert ctl("-j","activeworkspace",parse=True)["id"]==2
                dialogs.update(str(d) for d in anr_dialogs())
                samples+=1
                time.sleep(.8)
            ended=time.monotonic()
            assert p.poll()==0 and ended-hidden>=10 and samples>=5 and not dialogs,(name,p.poll(),ended-hidden,samples,dialogs)
            counters=dict(line.split("=",1) for line in stats.read_text().splitlines() if "=" in line and not line.startswith("cause "))
            assert int(counters["frames"])>0 and int(counters["readings_applied"])>=2,(name,counters)
            t=trace(log)
            assert t["pings"]>=2 and t["pings"]==t["pongs"] and not t["unanswered"] and not t["unmatched_pongs"],(name,t)
            report(name,elapsed=ended-started,hidden_seconds=ended-hidden,samples=samples,stats=counters,trace=t)
            p=None
        report("matrix_complete")
    finally:
        if p is not None:end(p)
        if other is not None:end(other)
try:
    main()
except Exception:
    traceback.print_exc()
    control=(root/"control.log").read_text(errors="replace") if (root/"control.log").exists() else ""
    report("probe_failed",control_tail=control[-3500:],protocol_lines=[l for l in control.splitlines() if re.search(r"xdg_wm_base[#@.]\d+\.(ping|pong)\(",l)][-30:],trace=trace(root/"control.log") if control else None)
    raise
finally:
    (root/"finished").touch()
