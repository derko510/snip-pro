"""
Live A/B stress test: Windows Snipping Tool vs C# Snip Pro vs Rust Snip Pro.
Each run: clear clipboard, press Win+Shift+S, wait for the overlay (foreground change),
drag a 300x200 box, wait for a 300x200 image on the clipboard. Records success + timings.
Aborts (and restores everything) if the cursor isn't where the script left it (user moved it).
"""
import ctypes, ctypes.wintypes as wt, json, os, shutil, subprocess, sys, time, glob, datetime

RUNS = int(os.environ.get("RUNS", "100"))
OUT = sys.argv[1]
u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
ctypes.windll.shcore.SetProcessDpiAwareness(2)

LOCAL = os.environ["LOCALAPPDATA"]
CS_EXE = os.path.join(LOCAL, r"Programs\SnipPro\SnipPro.exe")
CS_SETTINGS = os.path.join(LOCAL, r"SnipPro\settings.json")
RUST_EXE = r"C:\Users\derri\.cargo-targets\snip-pro\release\SnipPro.exe"
RUST_DIR = os.path.join(os.environ["TEMP"], "snippro-stress")
SHOTS = os.path.join(os.environ["USERPROFILE"], r"OneDrive\Pictures\Screenshots")

# ---------------------------------------------------------------- input
class KI(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]
class MI(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("mouseData", wt.DWORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]
class HI(ctypes.Structure):
    _fields_ = [("uMsg", wt.DWORD), ("wParamL", wt.WORD), ("wParamH", wt.WORD)]
class U(ctypes.Union):
    _fields_ = [("ki", KI), ("mi", MI), ("hi", HI)]
class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("u", U)]

def send(*inputs):
    arr = (INPUT * len(inputs))(*inputs)
    u32.SendInput(len(inputs), arr, ctypes.sizeof(INPUT))

def key(vk, up=False):
    i = INPUT(type=1); i.u.ki = KI(vk, 0, 2 if up else 0, 0, 0)
    if vk in (0x5B,): i.u.ki.dwFlags |= 1  # extended
    return i

SW, SH = u32.GetSystemMetrics(0), u32.GetSystemMetrics(1)
def mouse(x, y, flags):
    i = INPUT(type=0); i.u.mi = MI(int(x * 65535 / (SW - 1)), int(y * 65535 / (SH - 1)), 0, flags | 0x8000 | 0x0001, 0, 0)
    return i

expected = [None]
def move(x, y):
    send(mouse(x, y, 0)); expected[0] = (x, y)

def cursor():
    p = wt.POINT(); u32.GetCursorPos(ctypes.byref(p)); return (p.x, p.y)

class Abort(Exception): pass
def check_user():
    if expected[0] and abs(cursor()[0] - expected[0][0]) > 3 or expected[0] and abs(cursor()[1] - expected[0][1]) > 3:
        raise Abort(f"cursor moved to {cursor()} (expected {expected[0]}): user is back")

def win_shift_s():
    send(key(0x5B), key(0x10), key(0x53), key(0x53, True), key(0x10, True), key(0x5B, True))

def esc():
    send(key(0x1B), key(0x1B, True))

# ---------------------------------------------------------------- clipboard
u32.GetClipboardData.restype = ctypes.c_void_p
k32.GlobalLock.restype = ctypes.c_void_p
k32.GlobalLock.argtypes = [ctypes.c_void_p]
k32.GlobalUnlock.argtypes = [ctypes.c_void_p]

def clear_clip():
    for _ in range(20):
        if u32.OpenClipboard(None):
            u32.EmptyClipboard(); u32.CloseClipboard(); return True
        time.sleep(0.02)
    return False

def clip_size():
    if not u32.IsClipboardFormatAvailable(8):  # CF_DIB
        return None
    if not u32.OpenClipboard(None):
        return None
    try:
        h = u32.GetClipboardData(8)
        if not h: return None
        p = k32.GlobalLock(h)
        if not p: return None
        w = ctypes.c_int32.from_address(p + 4).value
        hh = abs(ctypes.c_int32.from_address(p + 8).value)
        k32.GlobalUnlock(h)
        return (w, hh)
    finally:
        u32.CloseClipboard()

# ---------------------------------------------------------------- one snip
X0, Y0, BW, BH = 1100, 600, 300, 200

def one_snip():
    check_user()
    clear_clip()
    fg0 = u32.GetForegroundWindow()
    at0 = u32.WindowFromPoint(wt.POINT(X0, Y0))
    t0 = time.perf_counter()
    win_shift_s()
    overlay_ms = None
    while time.perf_counter() - t0 < 4:
        if u32.GetForegroundWindow() != fg0 or u32.WindowFromPoint(wt.POINT(X0, Y0)) != at0:
            overlay_ms = (time.perf_counter() - t0) * 1000; break
        time.sleep(0.005)
    time.sleep(0.15)  # let the overlay paint / become interactive like a human would
    check_user()
    move(X0, Y0); time.sleep(0.03)
    send(mouse(X0, Y0, 0x0002)); time.sleep(0.03)
    for i in range(1, 7):
        move(X0 + BW * i // 6, Y0 + BH * i // 6); time.sleep(0.015)
    send(mouse(X0 + BW, Y0 + BH, 0x0004)); expected[0] = (X0 + BW, Y0 + BH)
    t1 = time.perf_counter()
    size = None
    while time.perf_counter() - t1 < 5:
        size = clip_size()
        if size: break
        time.sleep(0.01)
    done_ms = (time.perf_counter() - t0) * 1000
    ok = bool(size) and abs(size[0] - BW) <= 2 and abs(size[1] - BH) <= 2
    if not ok:
        esc(); time.sleep(1.0)  # close anything left open
    return {"ok": ok, "overlay_ms": overlay_ms, "total_ms": round(done_ms, 1), "clip": size}

def run_tool(name, results):
    print(f"== {name}", flush=True)
    rs = []
    for i in range(RUNS):
        r = one_snip(); rs.append(r)
        if not r["ok"]: print(f"  run {i+1}: FAIL {r}", flush=True)
        time.sleep(0.6)
        u32.SetForegroundWindow(u32.GetShellWindow())  # neutral foreground for the next run
        time.sleep(0.1)
    results[name] = rs
    ok = sum(r["ok"] for r in rs)
    print(f"  {ok}/{len(rs)} ok", flush=True)

# ---------------------------------------------------------------- environment control
def ps(cmd):
    return subprocess.run(["powershell", "-NoProfile", "-Command", cmd], capture_output=True, text=True).stdout

def stop_cs():
    ps("Get-Process SnipPro -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*Programs\\SnipPro*' } | Stop-Process -Force")

def stop_rust():
    ps("Get-Process SnipPro -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*cargo-targets*' } | Stop-Process -Force")

def snipping_tool_crashes():
    out = ps("(Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000; StartTime=(Get-Date).AddHours(-1)} -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'SnippingTool|ScreenClippingHost' }).Count")
    return int(out.strip() or 0)

def main():
    results = {}
    print("starting in 15 s; move the mouse to abort", flush=True)
    time.sleep(15)
    shots_before = set(glob.glob(os.path.join(SHOTS, "*")))
    started = time.time()
    backup = CS_SETTINGS + ".stress-backup"
    shutil.copy2(CS_SETTINGS, backup)
    subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/disable"], capture_output=True)
    crashes0 = snipping_tool_crashes()
    move(*cursor())
    try:
        # 1. Windows Snipping Tool (Snip Pro stopped so Win+Shift+S reaches Windows)
        stop_cs(); time.sleep(1.5)
        run_tool("windows", results)
        results["windows_crashes"] = snipping_tool_crashes() - crashes0

        # 2. Rust Snip Pro (isolated settings, Win+Shift+S, no auto-save)
        os.makedirs(RUST_DIR, exist_ok=True)
        json.dump({"FirstRunDone": True, "HotkeySnip": "Win+Shift+S", "AutoSave": False, "Mode": 0}, open(os.path.join(RUST_DIR, "settings.json"), "w"))
        env = dict(os.environ, SNIPPRO_DIR=RUST_DIR)
        subprocess.Popen([RUST_EXE, "--background"], env=env); time.sleep(2)
        run_tool("rust", results)
        stop_rust(); time.sleep(1)

        # 3. C# Snip Pro (installed; auto-save off for the test)
        s = json.load(open(CS_SETTINGS, encoding="utf-8-sig")); s["AutoSave"] = False; s["Mode"] = 0
        json.dump(s, open(CS_SETTINGS, "w"))
        subprocess.Popen([CS_EXE, "--background"]); time.sleep(4)
        run_tool("csharp", results)
    except Abort as e:
        results["aborted"] = str(e); print("ABORTED:", e, flush=True)
    finally:
        stop_rust()
        stop_cs(); time.sleep(1)
        shutil.copy2(backup, CS_SETTINGS); os.remove(backup)
        subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/enable"], capture_output=True)
        subprocess.Popen([CS_EXE, "--background"])
        # Windows' tool auto-saves each snip: remove only files it created during this test.
        new = [f for f in set(glob.glob(os.path.join(SHOTS, "*"))) - shots_before if os.path.getctime(f) >= started - 1 and os.path.basename(f).startswith("Screenshot")]
        for f in new:
            try: os.remove(f)
            except OSError: pass
        results["removed_windows_autosaves"] = len(new)
        json.dump(results, open(OUT, "w"), indent=1)
        print("done; results in", OUT, flush=True)

main()
