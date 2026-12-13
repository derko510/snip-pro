using Microsoft.Win32;

namespace SnipPro;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        bool background = args.Contains("--background") || Autostart.LaunchedByStartupTask(); // startup task / watchdog: no window
        bool snipNow = args.Contains("--snip");

        // "SnipPro.exe --edit <image>" opens an image in markup on its own, without the tray app.
        int editAt = Array.IndexOf(args, "--edit");
        if (editAt >= 0 && editAt + 1 < args.Length && File.Exists(args[editAt + 1]))
        {
            Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Bitmap img;
            using (var fromFile = new Bitmap(args[editAt + 1])) img = new Bitmap(fromFile); // don't keep the file locked
            using var _ = img;
            Application.Run(new EditorForm(img, Path.GetFullPath(args[editAt + 1])));
            return;
        }

        if (background && Settings.Load().ExitedSession == Session.Marker())
            return; // the user chose Exit this session; stay off until next sign-in

        Mutex single;
        EventWaitHandle poke, show;
        try
        {
            single = new Mutex(true, @"Local\SnipPro.SingleInstance", out bool first);
            poke = new EventWaitHandle(false, EventResetMode.AutoReset, @"Local\SnipPro.NewSnip");
            show = new EventWaitHandle(false, EventResetMode.AutoReset, @"Local\SnipPro.ShowWindow");
            if (!first)
            {
                if (!background)
                {
                    // Already running: opening Snip Pro again brings its window up (or snips, with --snip).
                    Native.AllowSetForegroundWindow(-1);
                    (snipNow ? poke : show).Set();
                    return;
                }
                // A hand-off restart: wait for the old copy to finish exiting.
                try { if (!single.WaitOne(TimeSpan.FromSeconds(8))) return; }
                catch (AbandonedMutexException) { }
            }
        }
        catch (UnauthorizedAccessException)
        {
            return; // an admin copy is already running
        }

        if (!background)
        {
            var st = Settings.Load();
            if (st.ExitedSession != null) { st.ExitedSession = null; st.Save(); }
        }

        Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
        Application.ThreadException += (_, e) => Log.Write("UI exception: " + e.Exception);
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Log.Write("fatal: " + e.ExceptionObject);

        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        SynchronizationContext.SetSynchronizationContext(new WindowsFormsSynchronizationContext());

        using (single)
        using (poke)
        using (show)
        using (var app = new TrayApp(poke, show, snipNow, showWindow: !background && !snipNow))
            Application.Run(app);
    }
}

internal static class Session
{
    /// <summary>Identifies this sign-in: changes when you sign out and back in or restart.</summary>
    public static string Marker()
    {
        try
        {
            var shell = System.Diagnostics.Process.GetProcessesByName("explorer")
                .Where(p => p.SessionId == System.Diagnostics.Process.GetCurrentProcess().SessionId)
                .Select(p => { try { return p.StartTime; } catch { return DateTime.MaxValue; } })
                .DefaultIfEmpty(DateTime.MaxValue).Min();
            return $"{System.Diagnostics.Process.GetCurrentProcess().SessionId}:{shell:O}";
        }
        catch { return "unknown"; }
    }
}

internal sealed class TrayApp : ApplicationContext, IAppHost
{
    private readonly Settings _settings = Settings.Load();
    private readonly KeyboardHook _hook;
    private readonly NotifyIcon _tray;
    private readonly SynchronizationContext _ui;
    private OverlayForm? _overlay;
    private ToastForm? _toast;
    private readonly RegisteredWaitHandle _pokeWait, _showWait;
    private MainForm? _main;
    private bool _restoreMain;
    private Form? _bringToFront;

    public TrayApp(EventWaitHandle poke, EventWaitHandle show, bool snipNow, bool showWindow)
    {
        _ui = SynchronizationContext.Current!;
        if (_settings.Mode == SnipMode.Freeform) _settings.Mode = SnipMode.Rectangle; // freeform was removed

        _hook = new KeyboardHook(_ui) { PrintScreenEnabled = _settings.PrintScreen };
        _hook.HotkeyPressed += OnHotkey;
        ApplyHotkeys();
        _hook.EscapePressed += () => _overlay?.Cancel();
        _hook.Start();

        _tray = new NotifyIcon
        {
            Icon = Theme.MakeIcon(SystemInformation.SmallIconSize.Width * 2),
            Text = "Snip Pro",
            Visible = _settings.ShowTrayIcon,
            ContextMenuStrip = BuildMenu(),
        };
        _tray.MouseClick += (_, e) => { if (e.Button == MouseButtons.Left) ShowMain(); };
        ApplyHotkeys(); // now that the menu exists, show the shortcut text in it

        SystemEvents.PowerModeChanged += OnPower;
        SystemEvents.SessionSwitch += OnSession;
        SystemEvents.DisplaySettingsChanged += OnDisplay;

        _pokeWait = ThreadPool.RegisterWaitForSingleObject(poke, (_, _) => _ui.Post(_ => StartSnip(), null), null, -1, false);
        _showWait = ThreadPool.RegisterWaitForSingleObject(show, (_, _) => _ui.Post(_ => ShowMain(), null), null, -1, false);

        if (!_settings.FirstRunDone)
        {
            _settings.FirstRunDone = true;
            _settings.Save();
            if (!Autostart.Install(false, out var err)) Log.Write("autostart: " + err);
            showWindow = true;
        }
        if (!Autostart.IsPackaged) Task.Run(() => { try { StartMenu.Ensure(); } catch (Exception ex) { Log.Write("start menu: " + ex.Message); } });
        if (showWindow) _ui.Post(_ => ShowMain(), null);

        if (_settings.FirstRunDone) Task.Run(() => { try { Autostart.MigrateFromRunKey(); } catch (Exception ex) { Log.Write("migrate: " + ex.Message); } });
        Task.Run(() => { try { _taskExists = Autostart.TaskExists(); } catch { } });
        Log.Write("started" + (Autostart.IsElevated ? " (admin)" : ""));
        if (snipNow) _ui.Post(_ => StartSnip(), null);
#if DEBUG
        if (Environment.GetCommandLineArgs().Contains("--show-shortcuts")) _ui.Post(_ => OpenShortcuts(), null);
        if (Environment.GetCommandLineArgs().Contains("--show-menu"))
            _ui.Post(_ =>
            {
                var menu = _tray.ContextMenuStrip!;
                menu.Show(new Point(900, 300));
                if (Environment.GetCommandLineArgs().Contains("--settings"))
                    ((ToolStripMenuItem)menu.Items.Cast<ToolStripItem>().First(i => i.Text == "Settings")).ShowDropDown();
            }, null);
#endif
    }

    private void OnPower(object? s, PowerModeChangedEventArgs e) { if (e.Mode == PowerModes.Resume) _hook.Reinstall(); }
    private void OnSession(object? s, SessionSwitchEventArgs e) { if (e.Reason is SessionSwitchReason.SessionUnlock or SessionSwitchReason.ConsoleConnect or SessionSwitchReason.RemoteConnect) _hook.Reinstall(); }
    private void OnDisplay(object? s, EventArgs e) => _hook.Reinstall();

    // ---------- the snip flow ----------

    private void OnHotkey(HotkeyAction a)
    {
        switch (a)
        {
            case HotkeyAction.Snip: StartSnip(); break;
            case HotkeyAction.SnipWindow: StartSnip(SnipMode.Window); break;
            case HotkeyAction.SnipFullScreen: StartSnip(SnipMode.FullScreen); break;
            case HotkeyAction.MarkUpLast: MarkUpLast(); break;
        }
    }

    /// <summary>Push the shortcuts from settings into the keyboard hook and the menu.</summary>
    public void ApplyHotkeys()
    {
        var list = new List<(Hotkey, HotkeyAction)>();
        foreach (HotkeyAction a in Enum.GetValues<HotkeyAction>())
            if (Hotkey.Parse(_settings.GetHotkey(a)) is { } hk) list.Add((hk, a));
        _hook.Bindings = list.ToArray();
        _hook.PrintScreenEnabled = _settings.PrintScreen;
        var snipKey = Hotkey.Parse(_settings.HotkeySnip)?.ToString();
        if (_snipItem != null) _snipItem.ShortcutKeyDisplayString = snipKey ?? "";
        if (_markItem != null) _markItem.ShortcutKeyDisplayString = Hotkey.Parse(_settings.HotkeyMarkUp)?.ToString() ?? "";
        if (_tray != null) _tray.Text = snipKey != null ? $"Snip Pro ({snipKey})" : "Snip Pro";
    }

    private ShortcutsForm? _shortcuts;

    private void OpenShortcuts()
    {
        if (_shortcuts != null && !_shortcuts.IsDisposed) { _shortcuts.Activate(); return; }
        _shortcuts = new ShortcutsForm(_settings, _hook, () => { _settings.Save(); ApplyHotkeys(); });
        _shortcuts.Show();
    }

    private void StartSnip() => StartSnip(null);

    private void StartSnip(SnipMode? forced)
    {
        if (_overlay != null && !_overlay.IsDisposed) return; // already snipping

        try
        {
            if (_toast != null && !_toast.IsDisposed) _toast.Close();

            // Freeze the screen first, then show the overlay over the frozen copy.
            var shot = ScreenGrab.CaptureVirtualScreen(out var bounds);
            var windows = ScreenGrab.VisibleWindows();

            var mode = forced ?? _settings.Mode;
            if (mode == SnipMode.FullScreen)
            {
                Deliver(new OverlayForm.Result(shot, false, bounds));
                RestoreMain();
                return;
            }

            var overlay = new OverlayForm(shot, bounds, windows, mode);
            overlay.ModeChanged += m => { _settings.Mode = m; _settings.Save(); RefreshMenuChecks(); };
            overlay.Completed += Deliver;
            overlay.FormClosed += (_, _) =>
            {
                _hook.InterceptEscape = false;
                if (ReferenceEquals(_overlay, overlay)) _overlay = null;
                RestoreMain();
            };
            _overlay = overlay;
            _hook.InterceptEscape = true;
            overlay.Show();
        }
        catch (Exception ex)
        {
            Log.Write("snip failed: " + ex);
            _hook.InterceptEscape = false;
            _overlay?.Dispose();
            _overlay = null;
            Notify("Snip Pro couldn't take that snip", "Try your shortcut again. Details are in the log file.");
            RestoreMain();
        }
    }

    private void Deliver(OverlayForm.Result r)
    {
        using var img = r.Image;
        bool copied = Output.CopyToClipboard(img, r.Transparent);

        string? path = null;
        if (_settings.AutoSave)
        {
            try { path = Output.SaveTo(img, _settings.SaveFolder); }
            catch (Exception ex)
            {
                Log.Write("save failed: " + ex.Message);
                try { path = Output.SaveTo(img, Settings.DefaultFolder); } catch { }
            }
        }

        Log.Write($"snip {img.Width}x{img.Height} copied={copied} saved={path ?? "no"}");

        _last?.Dispose();
        _last = new Bitmap(img);
        _lastPath = path;
        if (_main != null && !_main.IsDisposed) _main.AddSnip(img, path);

        if (_settings.OpenMarkup) _bringToFront = OpenEditor(img, path);
        else if (_settings.ShowPreview || !copied)
        {
            _toast = new ToastForm(img, copied, path, r.ScreenRect);
            _toast.Show();
        }
    }

    private Bitmap? _last;
    private string? _lastPath;

    /// <summary>Tray click: open the most recent snip in markup (or start a snip if there isn't one yet).</summary>
    private void MarkUpLast()
    {
        if (_last == null) { StartSnip(); return; }
        OpenEditor(_last, _lastPath);
    }

    public static Form? OpenEditor(Bitmap img, string? path)
    {
        try { var ed = new EditorForm(img, path); ed.Show(); return ed; }
        catch (Exception ex) { Log.Write("editor: " + ex); return null; }
    }

    // ---------- the app window ----------

    public Settings Settings => _settings;
    public bool StartupOn => _taskExists;

    /// <summary>Open (or bring forward) the Snip Pro window.</summary>
    public void ShowMain()
    {
        if (_main == null || _main.IsDisposed) _main = new MainForm(this);
        if (!_main.Visible) _main.Show();
        if (_main.WindowState == FormWindowState.Minimized) _main.WindowState = FormWindowState.Normal;
        _main.Activate();
        Native.SetForegroundWindow(_main.Handle);
    }

    /// <summary>Snip from the window: get the window out of the picture first, bring it back after.</summary>
    public void Snip(SnipMode? mode)
    {
        if (_overlay != null && !_overlay.IsDisposed) return;
        if (_main is { IsDisposed: false, Visible: true } && _main.WindowState != FormWindowState.Minimized)
        {
            _restoreMain = true;
            _main.Hide();
            var t = new System.Windows.Forms.Timer { Interval = 90 }; // one composed frame without the window
            t.Tick += (_, _) => { t.Dispose(); StartSnip(mode); };
            t.Start();
            return;
        }
        StartSnip(mode);
    }

    private void RestoreMain()
    {
        if (!_restoreMain) return;
        _restoreMain = false;
        if (_main == null || _main.IsDisposed) return;
        _main.Show();
        if (_bringToFront is { IsDisposed: false } f) f.Activate();
        else _main.Activate();
        _bringToFront = null;
    }

    public void SettingsChanged()
    {
        _settings.Save();
        ApplyHotkeys();
        _tray.Visible = _settings.ShowTrayIcon;
        RefreshMenuChecks();
    }

    void IAppHost.OpenShortcuts() => OpenShortcuts();
    void IAppHost.ToggleStartup() => ToggleStartup();
    void IAppHost.ToggleAdmin() => ToggleAdmin();
    void IAppHost.Quit() => ExitUntilNextSignIn();

    /// <summary>Tell the user something: a balloon if the tray icon is on, otherwise a line in the window.</summary>
    private void Notify(string title, string text)
    {
        if (_tray.Visible) { _tray.ShowBalloonTip(4000, title, text, ToolTipIcon.Warning); return; }
        ShowMain();
        _main!.ShowNotice(title + ". " + text, sticky: true);
    }

    // ---------- tray menu ----------

    private ToolStripMenuItem? _autoSave, _prtSc, _startup, _preview, _openMarkup, _admin;
    private volatile bool _taskExists;

    private void ToggleStartup()
    {
        string err;
        bool ok = _taskExists ? Autostart.Remove(out err) : Autostart.Install(Autostart.IsElevated, out err);
        if (!ok && err != "cancelled") { Log.Write("startup toggle: " + err); Notify("Couldn't change startup", Autostart.IsPackaged ? err : "Details are in the log."); }
        _taskExists = Autostart.TaskExists();
        RefreshMenuChecks();
    }

    /// <summary>Re-register the startup task with or without admin rights, then restart into it.</summary>
    private void ToggleAdmin()
    {
        bool wantAdmin = !Autostart.IsElevated;
        if (!Autostart.Install(wantAdmin, out var err))
        {
            if (err != "cancelled")
            {
                Log.Write("admin toggle: " + err);
                Notify("Couldn't switch modes", "Details are in the log.");
            }
            return;
        }
        _taskExists = true;
        Log.Write(wantAdmin ? "switching to admin mode" : "switching to standard mode");
        Autostart.RelaunchViaTaskAfterExit();
        ExitThread();
    }

    private void ExitUntilNextSignIn()
    {
        _settings.ExitedSession = Session.Marker();
        _settings.Save();
        ExitThread();
    }
    private readonly Dictionary<SnipMode, ToolStripMenuItem> _modeItems = new();

    private ToolStripMenuItem? _modeParent, _snipItem, _markItem;

    private ContextMenuStrip BuildMenu()
    {
        var m = new ContextMenuStrip { ShowImageMargin = false, ShowCheckMargin = true, Renderer = new DarkMenuRenderer() };

        m.Items.Add(new ToolStripMenuItem("Open Snip Pro", null, (_, _) => ShowMain()) { Font = new Font(Theme.FontFamilyStrong, 10f, FontStyle.Regular) });
        var snip = _snipItem = new ToolStripMenuItem("New snip", null, (_, _) => _ui.Post(_ => StartSnip(), null));
        m.Items.Add(snip);
        m.Items.Add(_markItem = new ToolStripMenuItem("Mark up last snip", null, (_, _) => MarkUpLast()));
        m.Items.Add(new ToolStripSeparator());

        // Mode: the parent shows the current choice, the submenu picks it.
        _modeParent = new ToolStripMenuItem("Mode");
        foreach (var (mode, label) in new[] { (SnipMode.Rectangle, "Rectangle"), (SnipMode.Window, "Window"), (SnipMode.FullScreen, "Full screen") })
        {
            var item = new ToolStripMenuItem(label, null, (_, _) => { _settings.Mode = mode; _settings.Save(); RefreshMenuChecks(); });
            _modeItems[mode] = item;
            _modeParent.DropDownItems.Add(item);
        }
        m.Items.Add(_modeParent);
        m.Items.Add(new ToolStripMenuItem("Open screenshots folder", null, (_, _) => { Directory.CreateDirectory(_settings.SaveFolder); Output.Open(_settings.SaveFolder); }));

        // Settings: everything you set once and forget.
        var settings = new ToolStripMenuItem("Settings");
        var d = settings.DropDownItems;
        _autoSave = new ToolStripMenuItem("Save snips automatically", null, (_, _) => { _settings.AutoSave = !_settings.AutoSave; _settings.Save(); RefreshMenuChecks(); });
        d.Add(_autoSave);
        d.Add(new ToolStripMenuItem("Change save folder\u2026", null, (_, _) => ChooseFolder()));
        d.Add(new ToolStripSeparator());
        _openMarkup = new ToolStripMenuItem("Open markup after each snip", null, (_, _) => { _settings.OpenMarkup = !_settings.OpenMarkup; _settings.Save(); RefreshMenuChecks(); });
        d.Add(_openMarkup);
        _preview = new ToolStripMenuItem("Show preview after each snip", null, (_, _) => { _settings.ShowPreview = !_settings.ShowPreview; _settings.Save(); RefreshMenuChecks(); });
        d.Add(_preview);
        _prtSc = new ToolStripMenuItem("Print Screen key also snips", null, (_, _) =>
        {
            _settings.PrintScreen = !_settings.PrintScreen; _settings.Save();
            _hook.PrintScreenEnabled = _settings.PrintScreen; RefreshMenuChecks();
        });
        d.Add(_prtSc);
        d.Add(new ToolStripMenuItem("Keyboard shortcuts\u2026", null, (_, _) => OpenShortcuts()));
        d.Add(new ToolStripSeparator());
        _startup = new ToolStripMenuItem("Start with Windows", null, (_, _) => ToggleStartup());
        d.Add(_startup);
        if (!Autostart.IsPackaged) // Store apps can't raise themselves to admin
        {
            _admin = new ToolStripMenuItem("Work over admin windows", null, (_, _) => ToggleAdmin());
            d.Add(_admin);
        }
        d.Add(new ToolStripSeparator());
        d.Add(new ToolStripMenuItem("Open log", null, (_, _) => Output.Open(Path.Combine(Log.Dir, "snip.log"))));
        m.Items.Add(settings);

        m.Items.Add(new ToolStripSeparator());
        m.Items.Add(new ToolStripMenuItem("Quit Snip Pro", null, (_, _) => ExitUntilNextSignIn()));

        m.Opening += (_, _) => RefreshMenuChecks();
        DarkMenuRenderer.Style(m);
        return m;
    }

    private void RefreshMenuChecks()
    {
        _main?.Invalidate();
        foreach (var (mode, item) in _modeItems) item.Checked = _settings.Mode == mode;
        if (_modeParent != null)
            _modeParent.Tag = _modeItems.TryGetValue(_settings.Mode, out var cur) ? cur.Text : null; // shown dimmed on the right
        if (_autoSave != null) _autoSave.Checked = _settings.AutoSave;
        if (_preview != null) _preview.Checked = _settings.ShowPreview;
        if (_openMarkup != null) _openMarkup.Checked = _settings.OpenMarkup;
        if (_prtSc != null) _prtSc.Checked = _settings.PrintScreen;
        if (_startup != null) _startup.Checked = _taskExists;
        if (_admin != null) _admin.Checked = Autostart.IsElevated;
    }

    private void ChooseFolder()
    {
        using var dlg = new FolderBrowserDialog { SelectedPath = _settings.SaveFolder, Description = "Save snips to" };
        if (dlg.ShowDialog() == DialogResult.OK) { _settings.SaveFolder = dlg.SelectedPath; _settings.Save(); }
    }

    protected override void ExitThreadCore()
    {
        SystemEvents.PowerModeChanged -= OnPower;
        SystemEvents.SessionSwitch -= OnSession;
        SystemEvents.DisplaySettingsChanged -= OnDisplay;
        _pokeWait.Unregister(null);
        _showWait.Unregister(null);
        if (_main != null && !_main.IsDisposed) { _main.AllowClose = true; _main.Close(); }
        _hook.Dispose();
        _tray.Visible = false;
        _tray.Dispose();
        Log.Write("exit");
        base.ExitThreadCore();
    }
}

/// <summary>
/// Tray menu: charcoal panel with rounded Windows 11 corners, roomy rows, a rounded hover pill,
/// dimmed shortcut hints and a blue checkmark. Softer than flat black so it sits well next to the taskbar.
/// </summary>
internal sealed class DarkMenuRenderer : ToolStripProfessionalRenderer
{
    private static readonly Color Panel = Color.FromArgb(0x20, 0x20, 0x23);
    private static readonly Color Hover = Color.FromArgb(0x30, 0x30, 0x35);
    private static readonly Color Line = Color.FromArgb(0x36, 0x36, 0x3B);

    public DarkMenuRenderer() : base(new Colors()) { RoundedEdges = false; }

    /// <summary>Apply spacing, font and window chrome to a menu built with this renderer.</summary>
    public static void Style(ContextMenuStrip m)
    {
        m.Font = new Font(Theme.FontFamily, 10f, FontStyle.Regular);
        m.Padding = new Padding(4, 6, 4, 6);
        m.DropShadowEnabled = true;
        StyleItems(m.Items, m.Renderer);
        Chrome(m);
    }

    private static void StyleItems(ToolStripItemCollection items, ToolStripRenderer renderer)
    {
        foreach (ToolStripItem item in items)
        {
            if (item is not ToolStripMenuItem mi) continue;
            mi.Padding = new Padding(4, 6, 8, 6);
            if (mi.HasDropDownItems && mi.DropDown is ToolStripDropDownMenu dd)
            {
                dd.Renderer = renderer;
                dd.ShowImageMargin = false;
                dd.ShowCheckMargin = true;
                dd.Font = new Font(Theme.FontFamily, 10f, FontStyle.Regular);
                dd.Padding = new Padding(4, 6, 4, 6);
                StyleItems(dd.Items, renderer);
                Chrome(dd);
            }
        }
    }

    private static void Chrome(ToolStripDropDown m)
    {
        m.HandleCreated += (_, _) =>
        {
            try
            {
                int round = 3; // DWMWCP_ROUNDSMALL
                Native.DwmSetWindowAttribute(m.Handle, Native.DWMWA_WINDOW_CORNER_PREFERENCE, ref round, 4);
                int border = Line.R | (Line.G << 8) | (Line.B << 16); // COLORREF
                Native.DwmSetWindowAttribute(m.Handle, 34 /*DWMWA_BORDER_COLOR*/, ref border, 4);
            }
            catch { }
        };
    }

    protected override void OnRenderToolStripBackground(ToolStripRenderEventArgs e)
    {
        using var b = new SolidBrush(Panel);
        e.Graphics.FillRectangle(b, e.AffectedBounds);
    }

    protected override void OnRenderToolStripBorder(ToolStripRenderEventArgs e) { } // DWM draws a rounded border

    protected override void OnRenderImageMargin(ToolStripRenderEventArgs e) { }

    protected override void OnRenderMenuItemBackground(ToolStripItemRenderEventArgs e)
    {
        if (!e.Item.Selected || !e.Item.Enabled) return;
        var g = e.Graphics;
        g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
        var r = new RectangleF(3, 1, e.Item.Width - 6, e.Item.Height - 2);
        using var path = Theme.Rounded(r, 5);
        using var b = new SolidBrush(Hover);
        g.FillPath(b, path);
    }

    protected override void OnRenderSeparator(ToolStripSeparatorRenderEventArgs e)
    {
        int y = e.Item.Height / 2;
        using var p = new Pen(Line, 1);
        e.Graphics.DrawLine(p, 10, y, e.Item.Width - 10, y);
    }

    protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
    {
        bool isShortcut = e.Item is ToolStripMenuItem mi && mi.ShortcutKeyDisplayString != null && e.Text == mi.ShortcutKeyDisplayString;
        e.TextColor = !e.Item.Enabled || isShortcut ? Theme.TextDim : Theme.Text;
        base.OnRenderItemText(e);

        // A submenu parent can carry its current value in Tag, drawn dimmed before the arrow.
        if (!isShortcut && e.Item.Tag is string hint && e.Item is ToolStripMenuItem { HasDropDownItems: true })
        {
            var r = new Rectangle(0, e.TextRectangle.Y, e.Item.Width - 34, e.TextRectangle.Height);
            TextRenderer.DrawText(e.Graphics, hint, e.TextFont, r, Theme.TextDim,
                TextFormatFlags.Right | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix);
        }
    }

    protected override void OnRenderItemCheck(ToolStripItemImageRenderEventArgs e)
    {
        var g = e.Graphics;
        var r = e.ImageRectangle;
        g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
        float s = r.Height / 16f;
        using var pen = new Pen(Theme.Signal, 1.9f * s) { StartCap = System.Drawing.Drawing2D.LineCap.Round, EndCap = System.Drawing.Drawing2D.LineCap.Round, LineJoin = System.Drawing.Drawing2D.LineJoin.Round };
        g.DrawLines(pen, new[]
        {
            new PointF(r.X + 3.5f * s, r.Y + 8.5f * s),
            new PointF(r.X + 6.8f * s, r.Y + 11.5f * s),
            new PointF(r.X + 12.5f * s, r.Y + 4.8f * s),
        });
    }

    protected override void OnRenderArrow(ToolStripArrowRenderEventArgs e)
    {
        e.ArrowColor = Theme.TextDim;
        base.OnRenderArrow(e);
    }

    private sealed class Colors : ProfessionalColorTable
    {
        public override Color ToolStripDropDownBackground => Panel;
        public override Color MenuBorder => Line;
        public override Color MenuItemBorder => Hover;
        public override Color MenuItemSelected => Hover;
        public override Color ImageMarginGradientBegin => Panel;
        public override Color ImageMarginGradientMiddle => Panel;
        public override Color ImageMarginGradientEnd => Panel;
        public override Color SeparatorDark => Line;
        public override Color SeparatorLight => Panel;
        public override Color CheckBackground => Panel;
        public override Color CheckSelectedBackground => Panel;
        public override Color CheckPressedBackground => Panel;
    }
}
