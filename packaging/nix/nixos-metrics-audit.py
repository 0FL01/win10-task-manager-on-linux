#!/usr/bin/env python3
import json, math, mmap, os, pathlib, queue, re, statistics, subprocess, sys, tempfile, threading, time
P=pathlib.Path

def read(p,default=''):
    try: return P(p).read_text().strip()
    except OSError: return default

def kv(p):
    out={}
    for l in read(p).splitlines():
        if ':' not in l: continue
        k,v=l.split(':',1); f=v.split()
        if f and f[0].isdigit(): out[k]=int(f[0])*(1024 if len(f)>1 and f[1]=='kB' else 1)
    return out

def pstat(pid):
    text=read(f'/proc/{pid}/stat'); a=text[text.rfind(')')+2:].split(); s=kv(f'/proc/{pid}/status'); io=kv(f'/proc/{pid}/io'); sm=kv(f'/proc/{pid}/smaps_rollup')
    if len(a)<20: return {}
    return dict(state=a[0],ppid=int(a[1]),ticks=int(a[11])+int(a[12]),threads=int(a[17]),start=int(a[19]),rss=s.get('VmRSS'),anon=s.get('RssAnon'),shmem=s.get('RssShmem'),swap=s.get('VmSwap'),pss=sm.get('Pss'),disk=io.get('read_bytes',0)+io.get('write_bytes',0))

def sample_network(iface):
    # Read the independent counters at receipt of the actual capture marker,
    # before the much slower /proc/process walk queues behind other samples.
    return dict(t=time.monotonic(),
                uptime=float(read('/proc/uptime','0').split()[0]),
                net={k:int(read(f'/sys/class/net/{iface}/statistics/{k}_bytes','0')) for k in ('rx','tx')})

def sample(pids,iface,disk):
    cpu={l.split()[0]:list(map(int,l.split()[1:9])) for l in read('/proc/stat').splitlines() if re.match(r'^cpu\d* ',l)}
    swap={}
    for line in read('/proc/swaps').splitlines()[1:]:
        f=line.split(); swap[f[0]]=[int(f[2])*1024,int(f[3])*1024,int(f[4])]
    z=[list(map(int,read(p).split()[:3])) for p in P('/sys/block').glob('zram*/mm_stat') if read(p)]
    dd=list(map(int,read(f'/sys/block/{disk}/stat').split()))
    net={k:int(read(f'/sys/class/net/{iface}/statistics/{k}_bytes','0')) for k in ('rx','tx')}
    return dict(t=time.monotonic(),cpu=cpu,mem=kv('/proc/meminfo'),swap=swap,z=[sum(c) for c in zip(*z)] if z else [0]*3,disk=dd,net=net,procs={str(pid):pstat(pid) for pid in pids if pid},uptime=float(read('/proc/uptime','0').split()[0]),handles=int(read('/proc/sys/fs/file-nr','0').split()[0]),nproc=sum(x.name.isdigit() for x in P('/proc').iterdir()),threads=sum(kv(x/'status').get('Threads',1) for x in P('/proc').iterdir() if x.name.isdigit()))

def worker(path):
    # Hold a known private RSS; activate a single-core CPU workload only while sentinel exists.
    a=bytearray(96*1024*1024)
    for i in range(0,len(a),4096): a[i]=1
    try: os.sched_setaffinity(0,{min(os.sched_getaffinity(0))})
    except OSError: pass
    while True:
        if P(path).exists():
            for i in range(150000): _=i*i
        else: time.sleep(.025)

def swap_worker():
    a=mmap.mmap(-1,64*1024*1024,flags=mmap.MAP_PRIVATE|mmap.MAP_ANONYMOUS)
    for off in range(0,len(a),4096): a[off:off+4]=b'ABCD'
    try: a.madvise(getattr(mmap,'MADV_PAGEOUT',21))
    except (OSError,ValueError): pass
    time.sleep(120)

def close(p):
    if p is not None and p.poll() is None:
        p.terminate()
        try:p.wait(5)
        except subprocess.TimeoutExpired:p.kill();p.wait()

def delta_cpu(a,b):
    d=[y-x for x,y in zip(a,b)]; t=sum(d); return (100*(t-d[3]-d[4])/t,100*(d[2]+d[5]+d[6])/t) if t else (0,0)

def report(mode,rs,ss,worker_pid,netpid,fiopid,iface,disk,system_pid,user_pid,has_nm,has_ud):
    result=[]
    def add(name,status,detail): result.append(dict(check=name,status=status,detail=detail))
    def chk(name,ok,detail): add(name,'PASS' if ok else 'FAIL',detail)
    def md(v): return round(statistics.median(v),2) if v else None
    usable=[i for i in range(16,len(rs)) if not rs[i].get('inventories_pending',False)]
    # Align to the daemon CPU observation time; the fixture capture is asynchronous.
    raw_samples=[s['capture'] for s in ss]
    aligned=[]
    for i,r in enumerate(rs):
        u=r['cpu']['uptime_seconds']; j=min(range(len(ss)),key=lambda j:abs(ss[j]['uptime']-u)); aligned.append(ss[j])
    ss=aligned
    active=usable
    idle=[]
    chk('inventory_completed',bool(usable),f'{len(usable)}/{len(rs)} mature')
    if not usable:
        add('network_inventory','INCONCLUSIVE',f'raw snapshots keys={sorted(set(k for r in rs for k in r.get("network_connections",{})))}')
        add('disk_inventory','INCONCLUSIVE',f'raw snapshots disks={sorted(set(d["id"] for r in rs for d in r.get("disks_info",[])))}')
        return result
    # Stable and dynamic kernel counters, independently sampled after each capture event.
    c=rs[usable[-1]]['cpu']; m=rs[usable[-1]]['mem_info']; s=ss[usable[-1]]
    cpu_count=len(s['cpu'])-1
    chk('cpu_topology',len(c['core_usage_percent'])==cpu_count and len(c['core_kernel_usage_percent'])==cpu_count and len(c.get('logical_cpus',[]))==cpu_count,f'cores={cpu_count}, reported={len(c["core_usage_percent"])}, logical={len(c.get("logical_cpus",[]))}')
    chk('cpu_percent_range',all(0<=v<=100 and math.isfinite(v) for i in usable for v in [rs[i]['cpu']['total_usage_percent'],rs[i]['cpu']['kernel_usage_percent']]+rs[i]['cpu']['core_usage_percent']+rs[i]['cpu']['core_kernel_usage_percent']), 'total/kernel/per-core finite 0..100')
    chk('cpu_uptime',abs(c['uptime_seconds']-s['uptime'])<=2,f'{c["uptime_seconds"]} vs {s["uptime"]:.2f}s')
    chk('cpu_process_count',abs(c['total_process_count']-s['nproc'])<=max(10,s['nproc']*.15),f'{c["total_process_count"]} vs {s["nproc"]}')
    chk('cpu_threads',abs(c['total_thread_count']-s['threads'])<=max(20,s['threads']*.2),f'{c["total_thread_count"]} vs {s["threads"]}')
    topo={int(p.parent.parent.name[3:]):int(read(p)) for p in P('/sys/devices/system/cpu').glob('cpu[0-9]*/topology/physical_package_id') if read(p).isdigit()}
    chk('cpu_socket_topology',bool(topo) and c.get('socket_count')==len(set(topo.values())) and all(topo.get(a.get('id'))==a.get('package_id') for a in c.get('logical_cpus',[]) if a.get('package_id') is not None),f'IPC sockets={c.get("socket_count")}, sysfs={len(set(topo.values()))}')
    mhz=[int(float(l.split(":",1)[1])) for l in read('/proc/cpuinfo').splitlines() if l.lower().startswith('cpu mhz')]
    freqs=[int(read(x))//1000 for x in P('/sys/devices/system/cpu/cpufreq').glob('policy*/scaling_cur_freq') if read(x).isdigit()]
    if freqs or mhz: chk('cpu_frequency_value',abs(c.get('current_frequency_mhz',0)-max(freqs or mhz))<=max(50,max(freqs or mhz)*.1),f'IPC={c.get("current_frequency_mhz")} MHz oracle={max(freqs or mhz)} MHz (virtual only)')
    else: add('cpu_frequency_value','UNEXERCISED',f'physical frequency absent; reported {c.get("current_frequency_mhz")} MHz may be BogoMIPS estimate')
    chk('cpu_handles',abs(c['total_handle_count']-s['handles'])<=max(512,s['handles']*.15),f'{c["total_handle_count"]} vs {s["handles"]}')
    if mode=='full':
        cv=[rs[i]['cpu']['total_usage_percent'] for i in active]; ov=[delta_cpu(ss[i-1]['cpu']['cpu'],ss[i]['cpu']['cpu'])[0] for i in active if ss[i]['t']>ss[i-1]['t']]
        chk('cpu_active_vs_kernel',bool(cv and ov) and abs(md(cv)-md(ov))<=20,f'IPC={md(cv)}%, /proc/stat={md(ov)}%, TCG may saturate aggregate CPU')
    # All memory fields with direct /proc/meminfo equivalents; static exact, dynamic bounded.
    mapping={'mem_total':'MemTotal','mem_free':'MemFree','mem_available':'MemAvailable','buffers':'Buffers','cached':'Cached','swap_cached':'SwapCached','active':'Active','inactive':'Inactive','active_anon':'Active(anon)','inactive_anon':'Inactive(anon)','active_file':'Active(file)','inactive_file':'Inactive(file)','unevictable':'Unevictable','m_locked':'Mlocked','swap_total':'SwapTotal','swap_free':'SwapFree','zswap':'Zswap','zswapped':'Zswapped','dirty':'Dirty','writeback':'Writeback','anon_pages':'AnonPages','mapped':'Mapped','sh_mem':'Shmem','k_reclaimable':'KReclaimable','slab':'Slab','s_reclaimable':'SReclaimable','s_unreclaim':'SUnreclaim','kernel_stack':'KernelStack','page_tables':'PageTables','sec_page_tables':'SecMemTables','nfs_unstable':'NFS_Unstable','bounce':'Bounce','writeback_tmp':'WritebackTmp','commit_limit':'CommitLimit','committed':'Committed_AS','vmalloc_total':'VmallocTotal','vmalloc_used':'VmallocUsed','vmalloc_chunk':'VmallocChunk','percpu':'Percpu','hardware_corrupted':'HardwareCorrupted','anon_huge_pages':'AnonHugePages','shmem_huge_pages':'ShmemHugePages','shmem_pmd_mapped':'ShmemPmdMapped','file_huge_pages':'FileHugePages','file_pmd_mapped':'FilePmdMapped','cma_total':'CmaTotal','cma_free':'CmaFree','huge_pages_total':'HugePages_Total','huge_pages_free':'HugePages_Free','huge_pages_rsvd':'HugePages_Rsvd','huge_pages_surp':'HugePages_Surp','hugepagesize':'Hugepagesize','hugetlb':'Hugetlb','direct_map4k':'DirectMap4k','direct_map2m':'DirectMap2M','direct_map1g':'DirectMap1G'}
    static={'mem_total','swap_total','commit_limit','vmalloc_total','hugepagesize','hardware_corrupted','huge_pages_total','cma_total'}
    bad=[]; good=[]; absent=[]
    for k,v in mapping.items():
        if v not in s['mem']:absent.append(k);continue
        hits=[]
        for i in usable:
            x=rs[i]['mem_info'].get(k); vals=[ss[j]['mem'][v] for j in range(max(0,i-1),min(len(ss),i+2)) if v in ss[j]['mem']]
            if x is None or not vals:hits.append(False);continue
            tol=0 if k in static or k.startswith('huge_pages_') else max(8*1024*1024, .15*max(vals))
            hits.append(min(vals)-tol<=x<=max(vals)+tol)
        (good if hits and sum(hits)/len(hits)>=.8 else bad).append(k)
    chk('memory_fields',not bad,f'{len(good)} fields match; bad={bad}; unavailable kernel fields={absent}')
    chk('swap_devices',all(set(s['swap'])=={v['name'] for v in m.get('swap_devices',[])} for i in [usable[-1]]) and all(v['size']==s['swap'][v['name']][0] and v['priority']==s['swap'][v['name']][2] for v in m.get('swap_devices',[]) if v['name'] in s['swap']),f'{len(s["swap"])} real swap areas; IPC={len(m.get("swap_devices",[]))}')
    zr=[m.get(k) for k in ('zram_orig_size','zram_compr_size','zram_mem_used')]; chk('zram_totals',all(abs(a-b)<=max(4*1024*1024,b*.10) for a,b in zip(zr,s['z'])),f'IPC={zr}, mm_stat={s["z"]}')
    add('zram_nonzero','PASS' if s['z'][0]>0 else 'UNEXERCISED',f'orig_data_size={s["z"][0]} bytes')
    # Own process identity, owner, hybrid PSS approximation and CPU rate.
    pid=str(worker_pid); matches=[i for i in usable if pid in rs[i]['running_processes'] and ss[i]['procs'].get(pid)]
    chk('process_identity',len(matches)==len(usable) and all(rs[i]['running_processes'][pid].get('start_time_ticks')==ss[i]['procs'][pid]['start'] and rs[i]['running_processes'][pid]['parent']==ss[i]['procs'][pid]['ppid'] and rs[i]['running_processes'][pid]['task_count']==ss[i]['procs'][pid]['threads'] for i in matches),f'{len(matches)}/{len(usable)} pid/start/parent/threads')
    chk('process_owner',bool(matches) and all(rs[i].get('process_users',{}).get(pid)=='tester' for i in matches),f'owner tester observed {sum(rs[i].get("process_users",{}).get(pid)=="tester" for i in matches)}/{len(matches)}')
    ps=[(rs[i]['running_processes'][pid]['usage_stats']['memory_usage'],ss[i]['procs'][pid].get('pss')) for i in matches if ss[i]['procs'][pid].get('pss')]
    chk('process_memory_pss',bool(ps) and md([abs(a-b)/max(b,1) for a,b in ps])<=.20,f'IPC median={md([a/1048576 for a,b in ps])} MiB Pss={md([b/1048576 for a,b in ps])} MiB; hybrid approximation')
    if mode=='full':
        activep=[i for i in active if i in matches and str(worker_pid) in ss[i-1]['procs'] and ss[i-1]['procs'][pid] and ss[i]['t']>ss[i-1]['t']]
        actual=[rs[i]['running_processes'][pid]['usage_stats']['cpu_usage'] for i in activep]; exp=[(ss[i]['procs'][pid]['ticks']-ss[i-1]['procs'][pid]['ticks'])/os.sysconf('SC_CLK_TCK')/(ss[i]['t']-ss[i-1]['t'])/cpu_count*100 for i in activep]
        chk('process_cpu_normalized',bool(actual and exp) and md(actual)>5 and abs(md(actual)-md(exp))<=15,f'IPC={md(actual)}%, /proc PID normalized={md(exp)}%')
    for k,sp in [('system_services',system_pid),('user_services',user_pid)]:
        name='tm-metric-system.service' if k=='system_services' else 'tm-metric-user.service'; items=[v for v in rs[usable[-1]][k].values() if v.get('name') in (name,name.removesuffix('.service'))]; chk(k,bool(items) and any(v.get('running') and v.get('pid')==sp for v in items),f'{name} systemctl PID={sp}, IPC matches={len(items)}; actual PID/state checked')
    # Disk, counters and workload. Unavailable device/provider is not a pass.
    disks=[next((d for d in rs[i]['disks_info'] if d['id']==disk or d['id'].endswith('/'+disk)),None) for i in usable]; dl=[(i,d) for i,d in zip(usable,disks) if d]
    chk('disk_inventory',bool(dl),f'{disk} present {len(dl)}/{len(usable)}, UDisks={has_ud}, kernel size={read(f"/sys/block/{disk}/size")} sectors')
    if dl:
        truths=int(read(f'/sys/block/{disk}/size','0'))*512
        chk('disk_capacity',all(d['capacity_bytes']==truths for i,d in dl),f'IPC={dl[-1][1]["capacity_bytes"]} kernel={truths}')
        last=dl[-1][1]; chk('disk_sector_size',last['sector_size']==int(read(f'/sys/block/{disk}/queue/logical_block_size','0')),f'logical size {last["sector_size"]}')
        vol=os.statvfs('/mnt/tm-metric'); expected_used=(vol.f_blocks-vol.f_bfree)*vol.f_frsize
        parts=last.get('partitions',{}); related=[v for v in parts.values() if '/mnt/tm-metric' in v.get('mountpoints',[])]
        chk('disk_mount_capacity',bool(related) and any(abs((v.get('used') or 0)-expected_used)<=max(16*1048576,expected_used*.15) for v in related),f'mounted filesystem used={expected_used} bytes; IPC matching partitions={len(related)}, values={[v.get("used") for v in related]}')
        chk('disk_total_counters',all(abs(d['rx_bytes_total']-ss[i]['disk'][2]*512)<=32*1048576 and abs(d['tx_bytes_total']-ss[i]['disk'][6]*512)<=32*1048576 for i,d in dl),f'last IPC={last["rx_bytes_total"]}/{last["tx_bytes_total"]}, kernel={ss[dl[-1][0]]["disk"][2]*512}/{ss[dl[-1][0]]["disk"][6]*512}')
        if mode=='full':
            da=[(i,d) for i,d in dl if i in active]; rates=[d['rx_speed_bytes_ps']+d['tx_speed_bytes_ps'] for i,d in da]; expected=[((ss[i]['disk'][2]-ss[i-1]['disk'][2])+(ss[i]['disk'][6]-ss[i-1]['disk'][6]))*512/(ss[i]['t']-ss[i-1]['t']) for i,d in da if ss[i]['t']>ss[i-1]['t']]
            chk('disk_load_rate',bool(rates and expected) and md(rates)>0 and abs(md(rates)-md(expected))<=max(2*1048576,md(expected)*.5),f'IPC={md(rates)} B/s, kernel={md(expected)} B/s')
            chk('disk_busy_latency',all(0<=d['busy_percent']<=100 and math.isfinite(d['response_time_ms']) and d['response_time_ms']>=0 for i,d in dl) and any(d['busy_percent']>0 for i,d in da),f'active busy median={md([d["busy_percent"] for i,d in da])}, latency median={md([d["response_time_ms"] for i,d in da])} ms')
    # Network data is sampled at its own IPC request; compare to the kernel
    # immediately after the actual capture, not a possibly older CPU timestamp.
    # Retain the prior CPU-aligned gate below and add an independent startup gate.
    all_network=[(i,r['network_connections'].get(iface)) for i,r in enumerate(rs)]
    all_present=[(i,n) for i,n in all_network if n]
    raw_diffs=[(i,abs(n['rx_total_bytes']-raw_samples[i]['net']['rx']),abs(n['tx_total_bytes']-raw_samples[i]['net']['tx'])) for i,n in all_present]
    chk('network_startup_inventory',len(all_present)==len(rs),f'IPC kernel interface present {len(all_present)}/{len(rs)} including startup')
    chk('network_capture_freshness',bool(raw_diffs) and all(max(rx,tx)<=8*1048576 for _,rx,tx in raw_diffs),f'capture-time max RX/TX difference={max((rx for _,rx,_ in raw_diffs),default=-1)}/{max((tx for _,_,tx in raw_diffs),default=-1)} bytes; failures={[i for i,rx,tx in raw_diffs if max(rx,tx)>8*1048576]}')
    nets=[(i,rs[i]['network_connections'].get(iface)) for i in usable]; nl=[(i,v) for i,v in nets if v]
    chk('network_inventory',bool(nl),f'{iface} kernel exists, NM={has_nm}, IPC present={len(nl)}/{len(usable)}, keys={sorted(set(k for i in usable for k in rs[i]["network_connections"]))}; kernel bytes first={ss[usable[0]]["net"]} last={ss[usable[-1]]["net"]}')
    if nl:
        last=nl[-1][1]; chk('network_mac',last.get('hw_address','').lower()==read(f'/sys/class/net/{iface}/address').lower(), 'MAC matches kernel')
        chk('network_total_counters',all(abs(v['rx_total_bytes']-ss[i]['net']['rx'])<=8*1048576 and abs(v['tx_total_bytes']-ss[i]['net']['tx'])<=8*1048576 for i,v in nl),f'IPC last RX/TX={last["rx_total_bytes"]}/{last["tx_total_bytes"]}, kernel={ss[nl[-1][0]]["net"]}')
        na=[(i,v) for i,v in nl if i in active]; rates=[v['rx_rate_bytes_ps']+v['tx_rate_bytes_ps'] for i,v in na]; expected=[sum(ss[i]['net'][k]-ss[i-1]['net'][k] for k in ('rx','tx'))/(ss[i]['t']-ss[i-1]['t']) for i,v in na if i>0 and ss[i]['t']>ss[i-1]['t']]; chk('network_rate',bool(rates and expected) and md(rates)>0 and abs(md(rates)-md(expected))<=max(512*1024,md(expected)*.5),f'IPC={md(rates)}, kernel={md(expected)} B/s')
        addresses=json.loads(subprocess.check_output(['ip','-j','address','show','dev',iface],text=True))[0]['addr_info']
        ipv4={a['local'] for a in addresses if a['family']=='inet'}
        chk('network_ipv4', '198.18.0.1' in ipv4 and last.get('ipv4_address') in ipv4, f'kernel IPv4={sorted(ipv4)}; IPC={last.get("ipv4_address")}')
        ipv6={a['local'] for a in addresses if a['family']=='inet6'}
        if ipv6:
            chk('network_ipv6',last.get('ipv6_address') in ipv6,f'kernel IPv6={sorted(ipv6)}; IPC={last.get("ipv6_address")}')
        else:
            chk('network_ipv6',not last.get('ipv6_address'), 'no IPv6 assigned; no invented address')
        chk('network_connected_state',last.get('state')==8 and read(f'/sys/class/net/{iface}/operstate')=='up',f'kernel operstate={read(f"/sys/class/net/{iface}/operstate")}, IPC state={last.get("state")} (connected=8)')
        speed=read(f'/sys/class/net/{iface}/speed'); known=int(speed)*125000 if speed.isdigit() and int(speed)>0 else None; chk('network_link_speed',last.get('max_speed_bytes_ps')==known,f'kernel speed={speed or "unknown"}, IPC={last.get("max_speed_bytes_ps")} bytes/s')
    if netpid:
        np=str(netpid); vals=[rs[i]['running_processes'].get(np,{}).get('usage_stats',{}).get('network_usage',0) for i in active]; chk('per_process_network',any(v>0 for v in vals) and not any(rs[i].get('network_unavailable') for i in active),f'peak={max(vals,default=0):.0f} B/s, traffic via own TCP process')
    if fiopid:
        fp=str(fiopid); vals=[rs[i]['running_processes'].get(fp,{}).get('usage_stats',{}).get('disk_usage',0) for i in active]; chk('per_process_disk',any(v>0 for v in vals),f'peak={max(vals,default=0):.0f} B/s')
    # Hardware absent vs collected: no claim of physical sensor qualification.
    for k,patt in [('fans','/sys/class/hwmon/hwmon*/fan*_input'),('temperatures','/sys/class/hwmon/hwmon*/temp*_input'),('batteries','/sys/class/power_supply/*'),('gpus','/sys/class/drm/card[0-9]*')]:
        import glob
        available=glob.glob(patt); observed=rs[usable[-1]].get(k,[]); add(k,'UNEXERCISED' if not available else 'INVENTORY_ONLY',f'kernel entries={len(available)}, IPC entries={len(observed)}; physical telemetry not qualified')
    udev=subprocess.run(['udevadm','info','-q','property','-p','/sys/devices/virtual/dmi/id'],capture_output=True,text=True); props=dict(l.split('=',1) for l in udev.stdout.splitlines() if '=' in l); sizes=[int(v) for k,v in props.items() if re.fullmatch(r'MEMORY_DEVICE_\d+_SIZE',k) and v.isdigit()]; dims=rs[usable[-1]].get('mem_devices',[]);
    if sizes: chk('memory_devices_inventory',sum(v.get('size',0) for v in dims)==sum(sizes),f'udev slots={len(sizes)}, IPC={len(dims)}, size sum={sum(sizes)}; virtual DMI only')
    else: add('memory_devices','UNEXERCISED',f'no udev MEMORY_DEVICE_SIZE props; DIMM count={len(dims)}')
    add('smart_and_privileged','UNEXERCISED',f'SMART entries={len(rs[usable[-1]].get("smart_data",{}))}; hardware helper not installed')
    return result

def run(mode,iface,disk,sp,up):
    total=40 if mode=='full' else 30; t=P(tempfile.mkdtemp(prefix='tmmetric-',dir='/tmp')); marker=t/'active'; output=t/'readings';
    w=subprocess.Popen([sys.executable,__file__,'worker',str(marker)]); sw=subprocess.Popen([sys.executable,__file__,'swap-worker']) if mode=='full' else None; fio=net=None; ss=[]; queue_=queue.Queue(); p=None
    try:
        marker.touch(); net=subprocess.Popen(['iperf3','-c','198.18.0.2','-t','240','-b','8M'],stdout=open(t/'iperf.log','w'),stderr=subprocess.STDOUT)
        if mode=='full': fio=subprocess.Popen(['fio','--name=tm-metric','--filename=/mnt/tm-metric/testfile','--size=64m','--rw=randrw','--bs=64k','--ioengine=sync','--thread=1','--direct=1','--rate=3m','--time_based','--runtime=240','--group_reporting'],stdout=open(t/'fio.log','w'),stderr=subprocess.STDOUT)
        time.sleep(3); assert net.poll() is None,read(t/'iperf.log'); assert fio is None or fio.poll() is None,read(t/'fio.log')
        p=subprocess.Popen(['taskmanager','--dump-readings',str(total),str(output)],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,bufsize=1); lines=[]
        def reader():
            for l in p.stderr:
                lines.append(l)
                if 'captured ' in l:
                    queue_.put((l,sample_network(iface)))
            queue_.put(None)
        threading.Thread(target=reader,daemon=True).start()
        while len(ss)<total:
            item=queue_.get(timeout=100)
            if item is None:break
            _,capture=item
            oracle=sample([w.pid,net.pid if net else 0,fio.pid if fio else 0],iface,disk)
            oracle['capture']=capture
            ss.append(oracle)
        p.wait(timeout=120); assert p.returncode==0,(p.returncode,lines[-20:]); rs=[json.loads(f.read_text()) for f in sorted(output.glob('readings-*.json'))]; assert len(rs)==len(ss)==total,(len(rs),len(ss),lines[-15:]);
        print('AUDIT_ENV',json.dumps({'mode':mode,'nix':subprocess.check_output(['nix','--version'],text=True).strip(),'snapshots':len(rs),'uid':os.getuid(),'iface':iface,'disk':disk,'networkmanager':subprocess.run(['systemctl','is-active','--quiet','NetworkManager']).returncode==0,'udisks':subprocess.run(['systemctl','is-active','--quiet','udisks2']).returncode==0}));
        print('AUDIT_TIMING',json.dumps({'capture_queue_lag_s_median':round(statistics.median([s['t']-s['capture']['t'] for s in ss]),3),'capture_queue_lag_s_max':round(max(s['t']-s['capture']['t'] for s in ss),3),'capture_cpu_age_s_median':round(statistics.median([s['capture']['uptime']-r['cpu']['uptime_seconds'] for r,s in zip(rs,ss)]),3)}))
        print('AUDIT_WORKLOAD',json.dumps({'iperf_running':net.poll() is None,'fio_running':fio.poll() is None if fio else None,'net_delta':{k:ss[-1]['net'][k]-ss[0]['net'][k] for k in ('rx','tx')},'disk_delta':[ss[-1]['disk'][j]-ss[0]['disk'][j] for j in (2,6)],'process_net_observed':sum(str(net.pid) in r['running_processes'] for r in rs),'process_disk_observed':sum(str(fio.pid) in r['running_processes'] for r in rs) if fio else None,'lag_s':round(statistics.median([s['uptime']-r['cpu']['uptime_seconds'] for r,s in zip(rs,ss)]),2)}))
        results=report(mode,rs,ss,w.pid,net.pid if net else None,fio.pid if fio else None,iface,disk,sp,up,subprocess.run(['systemctl','is-active','--quiet','NetworkManager']).returncode==0,subprocess.run(['systemctl','is-active','--quiet','udisks2']).returncode==0)
        for r in results: print('AUDIT',json.dumps(r,ensure_ascii=False))
        # Preserve compact aligned timing/counter evidence, not individual guest process lists.
        for i in range(16,len(rs)):
            r=rs[i]; k=ss[i]; d=next((x for x in r['disks_info'] if x['id']==disk),{}); n=r['network_connections'].get(iface,{}); pp=r['running_processes'].get(str(w.pid),{}).get('usage_stats',{})
            print('AUDIT_POINT',json.dumps({'i':i,'t':round(k['uptime'],2),'cpu_t':r['cpu']['uptime_seconds'],'cpu':r['cpu']['total_usage_percent'],'mem_free':r['mem_info']['mem_free'],'k_free':k['mem'].get('MemFree'),'worker_cpu':pp.get('cpu_usage'),'worker_mem':pp.get('memory_usage'),'worker_ticks':k['procs'].get(str(w.pid),{}).get('ticks'),'disk':{x:d.get(x) for x in ('rx_speed_bytes_ps','tx_speed_bytes_ps','rx_bytes_total','tx_bytes_total','busy_percent','response_time_ms')},'k_disk':[k['disk'][j] for j in (2,6,9)],'network':{x:n.get(x) for x in ('rx_rate_bytes_ps','tx_rate_bytes_ps','rx_total_bytes','tx_total_bytes')},'k_net':k['net'],'capture_net':k['capture']['net'],'capture_t':k['capture']['uptime']}))
        # Summarize known warnings, never dump all guest process data.
        for term in ('Unknown Package manager','Unknown DE','Failed to get device path','Failed to connect to NetworkManager','Failed to connect to UDisks','Failed to read memory device information','Failed to list systemd'):
            hits=sum(term.lower() in l.lower() for l in lines);print('AUDIT_LOG',term,hits)
        # Hardware UNEXERCISED / INVENTORY_ONLY is not an implicit pass or a
        # product failure. All exercised checks must pass, including freshness.
        failures=[r for r in results if r['status'] in ('FAIL','INCONCLUSIVE')]
        if failures: raise AssertionError(failures)
    finally:
        for x in [p,fio,net,w,sw]:close(x)
        import shutil;shutil.rmtree(t,ignore_errors=True)
if __name__=='__main__':
    if sys.argv[1]=='worker': worker(sys.argv[2])
    elif sys.argv[1]=='swap-worker': swap_worker()
    else:run(sys.argv[1],sys.argv[2],sys.argv[3],int(sys.argv[4]),int(sys.argv[5]))
