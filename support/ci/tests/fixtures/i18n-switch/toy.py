#!/usr/bin/python3
"""Synthetic control for the screenshot measurement harness; NOT Task Manager."""
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import os,sys,tkinter as tk
from pathlib import Path
import tomllib
r=tk.Tk()
r.title("Task Manager")
r.geometry("420x280+30+40")
p=Path(os.environ["XDG_CONFIG_HOME"])/"taskmanager/config.toml"
persistent="--no-config" not in sys.argv
lang="de" if os.environ.get("LANG","").startswith("de") else "en"
if persistent and p.exists():lang=tomllib.loads(p.read_text()).get("language",lang)
a=tk.Label(r, font=("Sans",18), fg="black", bg="white")
a.place(x=20,y=15,width=370,height=50)
b=tk.Label(r, font=("Sans",18), fg="black", bg="white")
b.place(x=20,y=75,width=370,height=50)
def render(language, mixed=False):
    a["text"] = ("Datei" if language=="de" else "File")
    if not mixed:b["text"] = ("Leistung" if language=="de" else "Performance")
def switch(language):
    render(language, language=="de" and os.environ.get("TM_TOY_MIXED")=="1")
    if persistent:
        p.parent.mkdir(parents=True,exist_ok=True)
        p.write_text(f'language = "{language}"\n')
render(lang)
tk.Button(r,text="English",command=lambda:switch("en")).place(x=20,y=170,width=160,height=50)
tk.Button(r,text="Deutsch",command=lambda:switch("de")).place(x=220,y=170,width=160,height=50)
r.mainloop()
