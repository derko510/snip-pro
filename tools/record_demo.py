"""
Record the demo video: Win+Shift+S -> drag a box -> toast -> Mark up -> arrow, box, text -> copy.

Uses a full-screen Edge kiosk window showing web/index.html as the backdrop, and only the primary monitor is
filmed, so nothing else on the desktop is. Takes over the mouse and keyboard for ~30 s. Writes demo-raw.mp4 to OUT_DIR.
Needs ffmpeg on PATH and a release-channel Snip Pro build (SNIPPRO_DEMO=1 keeps its toast visible
to the recorder). The installed Snip Pro is stopped for the recording and restarted afterwards.
"""
import ctypes, ctypes.wintypes as wt, json, os, shutil, subprocess, sys, tempfile, time, math

OUT_DIR = sys.argv[1]
APP = sys.argv[2]  # release-channel SnipPro.exe to film
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
SW, SH = u32.GetSystemMetrics(0), u32.GetSystemMetrics(1)
LOCAL = os.environ["LOCALAPPDATA"]
INSTALLED = os.path.join(LOCAL, r"Programs\SnipPro\SnipPro.exe")
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"

class KI(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]
class MI(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("mouseData", wt.DWORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]
class U(ctypes.Union):
    _fields_ = [("ki", KI), ("mi", MI)]
class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("u", U)]

def send(*a):
    arr = (INPUT * len(a))(*a); u32.SendInput(len(a), arr, ctypes.sizeof(INPUT))
def key(vk, up=False, uni=None):
    i = INPUT(type=1)
    if uni is not None:
        i.u.ki = KI(0, ord(uni), 4 | (2 if up else 0), 0, 0)
    else:
        i.u.ki = KI(vk, 0, (2 if up else 0) | (1 if vk == 0x5B else 0), 0, 0)
    return i
def tap(*vks):
    send(*[key(v) for v in vks], *[key(v, True) for v in reversed(vks)])
def typ(text, delay=0.07):
    for ch in text:
        send(key(0, uni=ch), key(0, True, uni=ch)); time.sleep(delay)
def mouse(x, y, flags=0):
    i = INPUT(type=0); i.u.mi = MI(int(x * 65535 / (SW - 1)), int(y * 65535 / (SH - 1)), 0, flags | 0x8000 | 0x0001, 0, 0)
    return i
def cur():
    p = wt.POINT(); u32.GetCursorPos(ctypes.byref(p)); return p.x, p.y
def glide(x, y, dur=0.6, down=False):
    """Human-looking eased move from the current position."""
    x0, y0 = cur(); n = max(2, int(dur * 60))
    for i in range(1, n + 1):
        t = i / n; e = 0.5 - 0.5 * math.cos(math.pi * t)
        send(mouse(x0 + (x - x0) * e, y0 + (y - y0) * e)); time.sleep(dur / n)
def drag(x0, y0, x1, y1, dur=1.0):
    glide(x0, y0, 0.5); time.sleep(0.15)
    send(mouse(x0, y0, 0x0002)); time.sleep(0.08)
    glide(x1, y1, dur); time.sleep(0.1)
    send(mouse(x1, y1, 0x0004))
def click(x, y):
    glide(x, y, 0.45); time.sleep(0.12); send(mouse(x, y, 0x0002)); time.sleep(0.06); send(mouse(x, y, 0x0004))

class RECT(ctypes.Structure):
    _fields_ = [("l", wt.LONG), ("t", wt.LONG), ("r", wt.LONG), ("b", wt.LONG)]
def find(cls, timeout=6):
    end = time.time() + timeout
    while time.time() < end:
        h = u32.FindWindowW(cls, None)
        if h and u32.IsWindowVisible(h): return h
        time.sleep(0.05)
    raise RuntimeError(f"window {cls} never appeared")
def rect(h):
    r = RECT(); u32.GetWindowRect(h, ctypes.byref(r)); return r

def ps(cmd):
    return subprocess.run(["powershell", "-NoProfile", "-Command", cmd], capture_output=True, text=True).stdout

class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]

def wait_for_idle(sec):
    li = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    while True:
        u32.GetLastInputInfo(ctypes.byref(li))
        if ((k32.GetTickCount() - li.dwTime) & 0xFFFFFFFF) / 1000 >= sec: return
        time.sleep(1)

def main():
    print("waiting for 30 s without mouse/keyboard input", flush=True)
    wait_for_idle(int(os.environ.get("IDLE", "30")))
    tmp = tempfile.mkdtemp(prefix="snippro-demo-")
    json.dump({"FirstRunDone": True, "HotkeySnip": "Win+Shift+S", "AutoSave": False, "Mode": 0, "ShowPreview": True}, open(os.path.join(tmp, "settings.json"), "w"))
    profile = os.path.join(tmp, "edge")
    subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/disable"], capture_output=True)
    ps("Get-Process SnipPro -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*Programs\\SnipPro*' } | Stop-Process -Force")
    edge = ff = app = None
    try:
        page = "file:///" + os.path.join(ROOT, "web", "index.html").replace("\\", "/")
        edge = subprocess.Popen([EDGE, "--kiosk", page, "--edge-kiosk-type=fullscreen", "--no-first-run", "--window-position=0,0",
                                 f"--user-data-dir={profile}", "--disable-features=Translate"])
        time.sleep(5)
        app = subprocess.Popen([APP, "--background"], env=dict(os.environ, SNIPPRO_DIR=tmp, SNIPPRO_DEMO="1"))
        time.sleep(2)
        send(mouse(SW * 0.62, SH * 0.72)); time.sleep(0.3)
        ff = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "gdigrab", "-framerate", "30", "-draw_mouse", "1",
                               "-offset_x", "0", "-offset_y", "0", "-video_size", f"{SW}x{SH}",  # primary monitor only
                               "-i", "desktop", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "16", "-pix_fmt", "yuv420p",
                               os.path.join(OUT_DIR, "demo-raw.mp4")], stdin=subprocess.PIPE)
        time.sleep(1.5)
        glide(SW * 0.55, SH * 0.6, 0.6); time.sleep(0.5)
        tap(0x5B, 0x10, 0x53)                       # Win+Shift+S
        find("SnipPro.Overlay"); time.sleep(0.9)
        drag(int(SW * 0.10), int(SH * 0.16), int(SW * 0.62), int(SH * 0.66), 1.3)
        t = find("SnipPro.Toast"); time.sleep(1.3)
        r = rect(t); s = u32.GetDpiForWindow(t) / 96
        click(int(r.l + (12 + 108 + 14 + 24) * s), int(r.b - (14 + 8) * s))   # "Mark up"
        e = find("SnipPro.Editor", 8); time.sleep(1.4)
        r = rect(e); W, H = r.r - r.l, r.b - r.t
        P = lambda fx, fy: (int(r.l + W * fx), int(r.t + H * fy))
        tap(0x52); time.sleep(0.4)                  # R: rectangle
        drag(*P(0.37, 0.285), *P(0.735, 0.415), 0.9); time.sleep(0.5)
        tap(0x41); time.sleep(0.4)                  # A: arrow
        drag(*P(0.16, 0.69), *P(0.355, 0.43), 0.8); time.sleep(0.5)
        tap(0x54); time.sleep(0.4)                  # T: text
        click(*P(0.05, 0.73)); time.sleep(0.4)
        typ("Snipped in 70 ms"); time.sleep(0.4)
        tap(0x1B); time.sleep(0.6)                  # finish text
        tap(0x11, 0x43); time.sleep(2.2)            # Ctrl+C
    finally:
        if ff:
            try: ff.communicate(b"q", timeout=20)
            except Exception: ff.kill()
        if app: ps(f"Stop-Process -Id {app.pid} -Force -ErrorAction SilentlyContinue")
        if edge:
            ps(f"Get-CimInstance Win32_Process -Filter \"Name='msedge.exe'\" | Where-Object {{ $_.CommandLine -like '*{os.path.basename(tmp)}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}")
        subprocess.run(["schtasks", "/change", "/tn", "SnipPro", "/enable"], capture_output=True)
        subprocess.Popen([INSTALLED, "--background"])
        time.sleep(2); shutil.rmtree(tmp, ignore_errors=True)
        print("recorded", os.path.join(OUT_DIR, "demo-raw.mp4"))

main()
