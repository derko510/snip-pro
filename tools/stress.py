"""
Live A/B stress test: Windows Snipping Tool vs the installed Snip Pro.
Tools run in interleaved blocks of 10 (rotating order). Each run: clear clipboard, press Win+Shift+S, wait for the overlay (foreground change),
drag a 300x200 box, wait for a 300x200 image on the clipboard. Records success + timings.
Aborts (and restores everything) if the cursor isn't where the script left it (user moved it).
"""
import ctypes, ctypes.wintypes as wt, json, os, shutil, subprocess, sys, time, glob, datetime

RUNS = int(os.environ.get("RUNS", "100"))
OUT = sys.argv[1]
u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
ctypes.windll.shcore.SetProcessDpiAwareness(2)

LOCAL = os.environ["LOCALAPPDATA"]
APP_EXE = os.path.join(LOCAL, r"Programs\SnipPro\SnipPro.exe")
APP_SETTINGS = os.path.join(LOCAL, r"SnipPro\settings.json")
SNIP_LOG = os.path.join(LOCAL, r"SnipPro\snip.log")
def screenshot_dirs():
    """Where snips get saved: Snip Pro's folder and Windows' Screenshots known folder (which can differ)."""
    dirs = {os.path.join(os.environ["USERPROFILE"], r"OneDrive\Pictures\Screenshots")}
    try:
        import winreg
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders") as k:
            dirs.add(os.path.expandvars(winreg.QueryValueEx(k, "{B7BEDE81-DF94-4682-A7D8-57A52620B86F}")[0]))
    except OSError:
        pass
    try:
        dirs.add(json.load(open(APP_SETTINGS, encoding="utf-8-sig")).get("SaveFolder") or "")
    except (OSError, ValueError):
        pass
    return [d for d in dirs if d and os.path.isdir(d)]

def png_size(path):
    try:
        with open(path, "rb") as f:
            h = f.read(24)
        if h[:8] == b"\x89PNG\r\n\x1a\n":
            return int.from_bytes(h[16:20], "big"), int.from_bytes(h[20:24], "big")
    except OSError:
        pass
    return None

def is_test_snip(path):
    sz = png_size(path)
    return bool(sz) and abs(sz[0] - BW) <= 2 and abs(sz[1] - BH) <= 2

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

sent_short = [0]
def send(*inputs):
    arr = (INPUT * len(inputs))(*inputs)
    n = u32.SendInput(len(inputs), arr, ctypes.sizeof(INPUT))
    if n != len(inputs): sent_short[0] += 1  # blocked (UIPI / secure desktop)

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

def describe_fg():
    h = u32.GetForegroundWindow()
    cls = ctypes.create_unicode_buffer(256); u32.GetClassNameW(h, cls, 256)
    pid = wt.DWORD(); u32.GetWindowThreadProcessId(h, ctypes.byref(pid))
    name = ""
    hp = k32.OpenProcess(0x1000, False, pid.value)
    if hp:
        buf = ctypes.create_unicode_buffer(512); n = wt.DWORD(512)
        if k32.QueryFullProcessImageNameW(hp, 0, buf, ctypes.byref(n)): name = os.path.basename(buf.value)
        k32.CloseHandle(hp)
    return f"{name}:{cls.value}"

def input_desktop():
    h = u32.OpenInputDesktop(0, False, 0x0001)
    if not h: return "unreadable"
    buf = ctypes.create_unicode_buffer(256); n = wt.DWORD()
    u32.GetUserObjectInformationW(h, 2, buf, 512, ctypes.byref(n)); u32.CloseDesktop(h)
    return buf.value

def snip_count():
    try:
        with open(SNIP_LOG, encoding="utf-8", errors="replace") as f:
            return sum(1 for line in f if " snip " in line)
    except OSError:
        return 0

def run_block(name, results, n):
    rs = results.setdefault(name, [])
    for _ in range(n):
        sent_short[0] = 0
        fg = describe_fg()
        if "Shell_SystemDialog" in fg or "PickerHost" in fg:
            # A system dialog owns the keyboard; no tool can get the hotkey. Don't count it against anyone.
            esc(); time.sleep(1.0)
            u32.SetForegroundWindow(u32.GetShellWindow()); time.sleep(0.3)
            fg = describe_fg()
            if "Shell_SystemDialog" in fg or "PickerHost" in fg:
                results.setdefault("skipped_system_dialog", []).append(name)
                print(f"  {name}: skipped (system dialog in front)", flush=True)
                time.sleep(2); continue
        log0 = snip_count()
        r = one_snip()
        # Who took it? Snip Pro logs every snip; Windows' tool doesn't. Catches a third tool answering.
        # The log line can land a little after the clipboard, so give it up to a second.
        end = time.perf_counter() + 1.0
        while snip_count() <= log0 and time.perf_counter() < end:
            time.sleep(0.05)
        r["by_snippro"] = snip_count() > log0
        if r["ok"] and r["by_snippro"] != (name == "snippro"):
            r["ok"] = False; r["wrong_tool"] = True
        r["fg_before"] = fg
        r["blocked_inputs"] = sent_short[0]
        if not r["ok"]:
            r["fg_after"] = describe_fg(); r["desktop"] = input_desktop()
            print(f"  {name} run {len(rs)+1}: FAIL {r}", flush=True)
        rs.append(r)
        time.sleep(0.6)
        u32.SetForegroundWindow(u32.GetShellWindow())  # neutral foreground for the next run
        time.sleep(0.1)
    print(f"  {name}: {sum(r['ok'] for r in rs)}/{len(rs)} ok so far", flush=True)

# ---------------------------------------------------------------- environment control
def ps(cmd):
    return subprocess.run(["powershell", "-NoProfile", "-Command", cmd], capture_output=True, text=True).stdout

def stop_app():
    ps("Get-Process SnipPro -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*Programs\\SnipPro*' } | Stop-Process -Force")

def other_snippers():
    return ps("(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^(Snipe|ShareX|Greenshot|Lightshot|Flameshot|Snagit)' -or ($_.ProcessName -eq 'SnipPro' -and $_.Path -notlike '*Programs\\SnipPro*') }).ProcessName").split()

def crashes_since(t, pattern):
    since = datetime.datetime.fromtimestamp(t).strftime("%Y-%m-%dT%H:%M:%S")
    out = ps(f"@(Get-WinEvent -FilterHashtable @{{LogName='Application'; Id=1000; StartTime=[datetime]'{since}'}} -ErrorAction SilentlyContinue | Where-Object {{ $_.Message -match '{pattern}' }}).Count")
    return int(out.strip() or 0)

def app_running():
    return bool(ps("Get-Process SnipPro -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*Programs\\SnipPro*' } | Select-Object -First 1 -ExpandProperty Id").strip())

class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]

def idle_seconds():
    li = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    u32.GetLastInputInfo(ctypes.byref(li))
    return ((k32.GetTickCount() - li.dwTime) & 0xFFFFFFFF) / 1000

def wait_for_idle(sec):
    while idle_seconds() < sec:
        time.sleep(1)

def main():
    results = {}
    idle_s = int(os.environ.get("IDLE", "60"))
    print(f"waiting until mouse and keyboard have been idle for {idle_s} s; afterwards, moving the mouse aborts", flush=True)
    wait_for_idle(idle_s)
    dirs = screenshot_dirs()
    shots_before = {f for d in dirs for f in glob.glob(os.path.join(d, "*"))}
    started = time.time()
    results["started"] = datetime.datetime.now().isoformat(timespec="seconds")
    backup = APP_SETTINGS + ".stress-backup"
    shutil.copy2(APP_SETTINGS, backup)
    subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/disable"], capture_output=True)
    move(*cursor())
    s = json.load(open(APP_SETTINGS, encoding="utf-8-sig")); s["AutoSave"] = False; s["Mode"] = 0
    json.dump(s, open(APP_SETTINGS, "w"))
    BLOCK = 10
    try:
        others = other_snippers()
        if others:
            raise Abort(f"other screenshot tools running: {others}")
        # Interleaved blocks so anything that disturbs the desktop hits both tools equally.
        for rnd in range(RUNS // BLOCK):
            print(f"== round {rnd+1}/{RUNS // BLOCK}", flush=True)
            order = ["windows", "snippro"] if rnd % 2 == 0 else ["snippro", "windows"]
            for name in order:
                stop_app(); time.sleep(1.2)
                if name == "snippro": subprocess.Popen([APP_EXE, "--background"]); time.sleep(1.5)
                run_block(name, results, BLOCK)
                if name == "snippro" and not app_running():
                    results["snippro_died"] = results.get("snippro_died", 0) + 1
                    print("  snippro: process gone after block!", flush=True)
            json.dump(results, open(OUT, "w"), indent=1)  # keep partial results if anything goes wrong
    except Abort as e:
        results["aborted"] = str(e); print("ABORTED:", e, flush=True)
    finally:
        stop_app(); time.sleep(1)
        shutil.copy2(backup, APP_SETTINGS); os.remove(backup)
        subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/enable"], capture_output=True)
        subprocess.Popen([APP_EXE, "--background"])
        results["ended"] = datetime.datetime.now().isoformat(timespec="seconds")
        results["windows_crashes"] = crashes_since(started, "SnippingTool|ScreenClippingHost")
        results["snippro_crashes"] = crashes_since(started, "SnipPro")
        # Windows' tool auto-saves each snip: remove only the 300x200 test images created during this test.
        new = [f for d in dirs for f in glob.glob(os.path.join(d, "*"))
               if f not in shots_before and os.path.getctime(f) >= started - 1 and is_test_snip(f)]
        for f in new:
            try: os.remove(f)
            except OSError: pass
        results["removed_test_snips"] = len(new)
        json.dump(results, open(OUT, "w"), indent=1)
        print("done; results in", OUT, flush=True)

main()
