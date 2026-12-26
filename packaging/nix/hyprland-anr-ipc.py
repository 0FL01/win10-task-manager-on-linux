#!/usr/bin/env python3
"""Independent actual Magpie NNG/Protobuf probe for disposable NixOS test guests."""
import argparse
import ctypes as C
import json
import os
import pathlib
import re
import shutil
import statistics
import struct
import subprocess
import tempfile
import time

def emit(**data):
    print("IPC_PROBE " + json.dumps(data, sort_keys=True), flush=True)

def varint(data, i):
    value=0
    for shift in range(0,70,7):
        if i>=len(data): raise ValueError("truncated varint")
        b=data[i];i+=1;value|=(b&127)<<shift
        if b<128:return value,i
    raise ValueError("invalid varint")

def fields(data):
    i=0;out={}
    while i<len(data):
        tag,i=varint(data,i);num=tag>>3;wire=tag&7
        if num==0:raise ValueError("invalid field id")
        if wire==0:value,i=varint(data,i)
        elif wire in (1,5):
            n=8 if wire==1 else 4
            if i+n>len(data):raise ValueError("truncated fixed value")
            value=data[i:i+n];i+=n
        elif wire==2:
            n,i=varint(data,i)
            if i+n>len(data):raise ValueError("truncated bytes")
            value=data[i:i+n];i+=n
        else:raise ValueError(f"unsupported wire type {wire}")
        out.setdefault(num,[]).append(value)
    return out

def one(f,n,default=None):
    v=f.get(n)
    return v[-1] if v else default

def text(f,n):
    value=one(f,n)
    return value.decode("utf-8") if isinstance(value,bytes) else None

class Socket(C.Structure):
    _fields_=[("id",C.c_uint32)]

class Client:
    def __init__(self,path,lib):
        self.lib=C.CDLL(lib)
        self.s=Socket()
        l=self.lib
        l.nng_req0_open.argtypes=[C.POINTER(Socket)]
        l.nng_dial.argtypes=[Socket,C.c_char_p,C.c_void_p,C.c_int]
        l.nng_send.argtypes=[Socket,C.c_void_p,C.c_size_t,C.c_int]
        l.nng_recv.argtypes=[Socket,C.c_void_p,C.POINTER(C.c_size_t),C.c_int]
        l.nng_close.argtypes=[Socket]
        l.nng_strerror.argtypes=[C.c_int]; l.nng_strerror.restype=C.c_char_p
        setter=getattr(l,"nng_socket_set_ms",None) or l.nng_setopt_ms
        setter.argtypes=[Socket,C.c_char_p,C.c_int32]
        self.check(l.nng_req0_open(C.byref(self.s)))
        try:
            self.check(setter(self.s,b"recv-timeout",15000))
            self.check(setter(self.s,b"send-timeout",15000))
            self.check(l.nng_dial(self.s,path.encode(),None,0))
        except BaseException:
            self.close()
            raise
    def check(self,code):
        if code:raise RuntimeError(self.lib.nng_strerror(code).decode())
    def request(self,number):
        # Actual generated proto2 Request oneof field, with empty message payload.
        assert 0<number<16
        req=bytes([(number<<3)|2,0])
        buf=C.create_string_buffer(req)
        self.check(self.lib.nng_send(self.s,buf,len(req),0))
        out=C.create_string_buffer(4*1024*1024); size=C.c_size_t(len(out))
        self.check(self.lib.nng_recv(self.s,out,C.byref(size),0))
        body=one(fields(out.raw[:size.value]),number)
        if not isinstance(body,bytes):raise ValueError("unexpected response body")
        result=one(fields(body),1)
        if not isinstance(result,bytes):raise ValueError("response error rather than result")
        return fields(result)
    def close(self):
        self.lib.nng_close(self.s)

def network(client,iface):
    def witness():
        return {k:int(pathlib.Path(f"/sys/class/net/{iface}/statistics/{k}_bytes").read_text()) for k in ("rx","tx")}
    timings=[];rates=[];valid=0;totals=[];prev=None
    for i in range(24):
        before=witness();t=time.monotonic()
        result=client.request(9);elapsed=time.monotonic()-t;after=witness()
        conn=None
        for encoded in result.get(1,[]):
            entry=fields(encoded)
            if text(entry,1)==iface:
                conn=fields(one(entry,2,b""));break
        assert conn is not None, f"{iface} missing at request {i}"
        actual={"tx":one(conn,7),"rx":one(conn,9)}
        # No late observer alignment: the real sampling instant must be inside
        # the request/response witness bounds for this live monotonic link.
        assert all(before[k]<=actual[k]<=after[k] for k in before),(i,before,actual,after)
        rate=struct.unpack("<f",one(conn,6,b"\0"*4))[0]+struct.unpack("<f",one(conn,8,b"\0"*4))[0]
        if i:
            timings.append(elapsed*1000);rates.append(rate)
            assert all(actual[k]>=prev[k] for k in actual), (prev,actual)
        prev=actual;totals.append(actual);valid+=1
        time.sleep(.8)
    delta=sum(totals[-1][k]-totals[0][k] for k in totals[0])
    emit(kind="network",iface=iface,checks=valid,delta=delta,median_ms=statistics.median(timings),
         max_ms=max(timings),median_bps=statistics.median(rates))
    assert delta>1024*1024 and statistics.median(rates)>0, "traffic not activated"

def about(client):
    deadline=time.monotonic()+30
    while time.monotonic()<deadline:
        f=client.request(1)
        if one(f,4)==1:
            os_info=fields(one(f,1,b"")); de_info=fields(one(f,2,b""))
            emit(kind="about",os_id=text(os_info,3),package_manager=text(os_info,19),
                 package_manager_version=text(os_info,20),desktop=text(de_info,1),
                 desktop_version=text(de_info,2),windowing_system=text(de_info,3))
            return
        time.sleep(.4)
    raise RuntimeError("actual backend About did not become ready")

def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("--lib",required=True)
    parser.add_argument("--network")
    parser.add_argument("--about",action="store_true")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tm-ipc-",dir=os.environ.get("XDG_RUNTIME_DIR","/tmp")) as tmp:
        path=pathlib.Path(tmp)/"magpie.ipc";address="ipc://"+str(path)
        # Explicit actual installed program; not a synthetic data source.
        exe=pathlib.Path(shutil.which("taskmanager")).resolve().parent/"missioncenter-magpie"
        with open(pathlib.Path(tmp)/"daemon.log","w+") as log:
            proc=subprocess.Popen([str(exe),"--addr",address],stdout=log,stderr=subprocess.STDOUT)
            client=None
            try:
                end=time.monotonic()+20
                while not path.exists():
                    if proc.poll() is not None or time.monotonic()>end: raise RuntimeError("daemon did not bind")
                    time.sleep(.1)
                client=Client(address,args.lib)
                if args.network:network(client,args.network)
                if args.about:about(client)
            finally:
                if client is not None:client.close()
                if proc.poll() is None:
                    proc.terminate()
                    try:proc.wait(8)
                    except subprocess.TimeoutExpired:proc.kill();proc.wait()
                log.seek(0)
                lines=[line.strip() for line in log if re.search(r"Unknown Package manager|Unknown DE|Failed to get command output|IPC didn't respond",line,re.I)]
                emit(kind="daemon_warning_summary",warnings=lines[:20])
if __name__=="__main__":main()
