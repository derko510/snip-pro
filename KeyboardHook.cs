using System.Runtime.InteropServices;
using static SnipPro.Native;

namespace SnipPro;

/// <summary>
/// Global low-level keyboard hook that owns Win+Shift+S (and optionally Print Screen).
///
/// Why this is reliable where the built-in shortcut is not:
///  - Runs on its own dedicated thread with its own message pump, so a busy UI can never
///    make the hook miss Windows' LowLevelHooksTimeout (which silently uninstalls hooks).
///  - The callback does no work: it only posts a message to the UI thread and returns.
///  - A watchdog re-installs the hook every few seconds and after sleep/unlock, so even if
///    Windows drops it, the shortcut comes back on its own within seconds.
///  - The delegate is held in a field so the GC can never collect it.
/// </summary>
internal sealed class KeyboardHook : IDisposable
{
    private const uint MSG_REINSTALL = WM_APP + 1;
    private const uint WATCHDOG_MS = 10_000;

    private readonly LowLevelKeyboardProc _proc; // keep alive: never let the GC collect this
    private readonly SynchronizationContext _ui;
    private readonly Thread _thread;
    private IntPtr _hook;
    private uint _threadId;
    private readonly HashSet<int> _swallowed = new(); // keys whose key-up we must also eat (hook thread only)

    public event Action<HotkeyAction>? HotkeyPressed;
    public event Action? EscapePressed;

    /// <summary>The active shortcuts. Replace the whole array to change them (read on the hook thread).</summary>
    public volatile (Hotkey Key, HotkeyAction Action)[] Bindings = Array.Empty<(Hotkey, HotkeyAction)>();

    /// <summary>Also treat a bare Print Screen press as "new snip".</summary>
    public volatile bool PrintScreenEnabled;

    /// <summary>
    /// While set, the next key combination is captured and handed to this callback instead of acting
    /// on it, so the shortcut editor can record combos Windows would otherwise grab (like Win+Shift+S).
    /// </summary>
    public volatile Action<Hotkey>? Recorder;
    /// <summary>While an overlay is showing, swallow Esc and route it to the overlay.</summary>
    public volatile bool InterceptEscape;

    public int InstallCount { get; private set; }

    public KeyboardHook(SynchronizationContext ui)
    {
        _ui = ui;
        _proc = HookProc;
        _thread = new Thread(Run) { IsBackground = true, Name = "Snip Pro keyboard hook", Priority = ThreadPriority.Highest };
    }

    public void Start()
    {
        using var ready = new ManualResetEventSlim();
        _thread.Start(ready);
        ready.Wait(5000);
    }

    /// <summary>Ask the hook thread to re-install immediately (e.g. after resume or unlock).</summary>
    public void Reinstall()
    {
        if (_threadId != 0) PostThreadMessage(_threadId, MSG_REINSTALL, IntPtr.Zero, IntPtr.Zero);
    }

    private void Run(object? state)
    {
        _threadId = GetCurrentThreadId();
        Install();
        SetTimer(IntPtr.Zero, UIntPtr.Zero, WATCHDOG_MS, IntPtr.Zero);
        ((ManualResetEventSlim)state!).Set();

        while (GetMessage(out var msg, IntPtr.Zero, 0, 0) > 0)
        {
            if (msg.message == WM_TIMER || msg.message == MSG_REINSTALL)
            {
                Install();
                continue;
            }
            TranslateMessage(ref msg);
            DispatchMessage(ref msg);
        }

        if (_hook != IntPtr.Zero) UnhookWindowsHookEx(_hook);
        _hook = IntPtr.Zero;
    }

    /// <summary>Install a fresh hook, then remove the old one. No gap: callbacks only run while we pump.</summary>
    private void Install()
    {
        var fresh = SetWindowsHookEx(WH_KEYBOARD_LL, _proc, GetModuleHandle(null), 0);
        if (fresh == IntPtr.Zero)
        {
            Log.Write($"SetWindowsHookEx failed: {Marshal.GetLastWin32Error()}");
            return; // keep the old one, try again on the next tick
        }
        if (_hook != IntPtr.Zero) UnhookWindowsHookEx(_hook);
        _hook = fresh;
        InstallCount++;
    }

    private IntPtr HookProc(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0)
        {
            try
            {
                var k = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
                int m = (int)wParam;
                bool down = m == WM_KEYDOWN || m == WM_SYSKEYDOWN;
                bool up = m == WM_KEYUP || m == WM_SYSKEYUP;
                if (ProcessKey((int)k.vkCode, down, up)) return 1;
            }
            catch
            {
                // Never let an exception escape a hook callback.
            }
        }
        return CallNextHookEx(_hook, nCode, wParam, lParam);
    }

    // Seams so the decision logic can be tested by feeding it key events directly, with no real input.
    internal Func<int, bool> KeyIsDown = IsDown;
    internal Action MaskKey = SendMaskKey;

    /// <summary>Decide what to do with one key event. Returns true to swallow it.</summary>
    internal bool ProcessKey(int vk, bool down, bool up)
    {
        if (vk == VK_MASK || Hotkey.IsModifierVk(vk)) return false;

        if (up)
        {
            if (_swallowed.Remove(vk)) return true;
            return false;
        }

        if (down)
        {
            bool repeat = _swallowed.Contains(vk);
            var pressed = new Hotkey(KeyIsDown(VK_LWIN) || KeyIsDown(VK_RWIN), KeyIsDown(VK_CONTROL), KeyIsDown(VK_MENU), KeyIsDown(VK_SHIFT), vk);

            var recorder = Recorder;
            if (recorder != null)
            {
                if (!repeat)
                {
                    Recorder = null;
                    if (pressed.Win || pressed.Alt) MaskKey();
                    _ui.Post(_ => recorder(pressed), null);
                }
                _swallowed.Add(vk);
                return true;
            }

            if (vk == VK_ESCAPE && InterceptEscape && !pressed.HasModifier)
            {
                if (!repeat) Fire(EscapePressed);
                _swallowed.Add(vk);
                return true;
            }

            foreach (var (key, action) in Bindings)
            {
                if (key != pressed) continue;
                if (!repeat)
                {
                    if (key.Win || key.Alt) MaskKey(); // keep Start / the menu bar from opening on release
                    var a = action;
                    var h = HotkeyPressed;
                    if (h != null) _ui.Post(_ => h(a), null);
                }
                _swallowed.Add(vk);
                return true;
            }

            if (vk == VK_SNAPSHOT && PrintScreenEnabled && !pressed.HasModifier)
            {
                if (!repeat) { var h = HotkeyPressed; if (h != null) _ui.Post(_ => h(HotkeyAction.Snip), null); }
                _swallowed.Add(vk);
                return true;
            }

            _swallowed.Remove(vk); // a normal key press always gets through
        }
        return false;
    }

    private void Fire(Action? a)
    {
        if (a != null) _ui.Post(_ => a(), null);
    }

    /// <summary>
    /// Windows opens the Start menu when Win is pressed and released with no other key in between.
    /// Because we swallow the S, inject a harmless unassigned key so Start stays closed.
    /// </summary>
    private static void SendMaskKey()
    {
        var inputs = new INPUT[2];
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].u.ki.wVk = VK_MASK;
        inputs[1].type = INPUT_KEYBOARD;
        inputs[1].u.ki.wVk = VK_MASK;
        inputs[1].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(2, inputs, Marshal.SizeOf<INPUT>());
    }

    public void Dispose()
    {
        if (_threadId != 0) PostThreadMessage(_threadId, WM_QUIT, IntPtr.Zero, IntPtr.Zero);
    }
}
