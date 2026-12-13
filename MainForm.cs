using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using static SnipPro.Native;

namespace SnipPro;

/// <summary>What the app window needs from the running app. Lets tests drive the window with a fake.</summary>
internal interface IAppHost
{
    Settings Settings { get; }
    bool StartupOn { get; }
    /// <summary>Start a snip from the window: the window gets out of the way first.</summary>
    void Snip(SnipMode? mode);
    /// <summary>Save settings and apply them (hotkeys, Print Screen, tray icon).</summary>
    void SettingsChanged();
    void OpenShortcuts();
    void ToggleStartup();
    void ToggleAdmin();
    void Quit();
}

internal sealed class RecentSnip
{
    public string? Path;      // null: the snip wasn't saved, Full holds it
    public DateTime When;
    public Size Size;
    public Bitmap? Thumb;
    public Bitmap? Full;
    public bool ThumbFailed;
}

/// <summary>
/// The Snip Pro window. The big framed "New snip" target at the top is the one bold thing; below it the
/// mode switch and your recent snips. Closing the window only hides it, so the shortcut keeps working.
/// Everything is hand-painted (like the overlay and the shortcuts window) to match the rest of the app.
/// </summary>
internal sealed class MainForm : Form
{
    internal enum Page { Home, Settings }

    private const int MaxRecent = 60, MaxUnsaved = 12;

    private readonly IAppHost _host;
    private readonly SynchronizationContext _ui;
    internal Page CurrentPage { get; private set; } = Page.Home;
    internal readonly List<RecentSnip> Recent = new();
    private readonly Dictionary<string, RecentSnip> _cache = new(StringComparer.OrdinalIgnoreCase);
    private int _loadGen;

    private float _s = 1;
    private Font _brand = null!, _hero = null!, _body = null!, _small = null!, _key = null!, _head = null!;
    private readonly List<(Rectangle r, string id, Action? click)> _hits = new();
    private string _hover = "";
    private int _scroll, _maxScroll;
    private Rectangle _viewport;
    private string _notice = "";
    private readonly System.Windows.Forms.Timer _noticeTimer = new() { Interval = 3500 };

    /// <summary>Set by the app when it really quits; otherwise closing the window just hides it.</summary>
    internal bool AllowClose;

    public MainForm(IAppHost host)
    {
        _host = host;
        _ui = SynchronizationContext.Current ?? new WindowsFormsSynchronizationContext();

        Text = "Snip Pro";
        Icon = Theme.MakeIcon(32);
        BackColor = Theme.Surface;
        AutoScaleMode = AutoScaleMode.None;
        StartPosition = FormStartPosition.CenterScreen;
        KeyPreview = true;
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        _noticeTimer.Tick += (_, _) => { _noticeTimer.Stop(); _notice = ""; Relayout(); };
    }

    // ---------------------------------------------------------------- window plumbing

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        try
        {
            int on = 1; DwmSetWindowAttribute(Handle, 20, ref on, 4);                 // dark title bar
            int black = 0; DwmSetWindowAttribute(Handle, 35, ref black, 4);           // black caption
            int edge = Theme.Edge.R | (Theme.Edge.G << 8) | (Theme.Edge.B << 16); DwmSetWindowAttribute(Handle, 34, ref edge, 4);
            int noAnim = 1; DwmSetWindowAttribute(Handle, 3, ref noAnim, 4);          // hide instantly before a snip
        }
        catch { }
        Rescale(first: true);
    }

    protected override void OnDpiChanged(DpiChangedEventArgs e)
    {
        base.OnDpiChanged(e);
        Rescale(first: false);
    }

    private int R(float v) => (int)Math.Round(v * _s);

    private void Rescale(bool first)
    {
        _s = DeviceDpi / 96f;
        foreach (var f in new[] { _brand, _hero, _body, _small, _key, _head }) f?.Dispose();
        _brand = new Font(Theme.FontFamilyStrong, 16f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _hero = new Font(Theme.FontFamilyStrong, 30f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _head = new Font(Theme.FontFamilyStrong, 15f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _body = new Font(Theme.FontFamily, 14f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _small = new Font(Theme.FontFamily, 12.5f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _key = new Font(Theme.FontFamilyStrong, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        MinimumSize = SizeFromClientSize(new Size(R(560), R(520)));
        if (first) ClientSize = new Size(R(820), R(680));
        Relayout();
    }

    protected override void OnResize(EventArgs e)
    {
        base.OnResize(e);
        if (IsHandleCreated) Relayout();
    }

    protected override void OnVisibleChanged(EventArgs e)
    {
        base.OnVisibleChanged(e);
        if (Visible) ReloadRecent();
    }

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        // The window is just a view: closing it leaves the shortcut working in the background.
        if (!AllowClose && e.CloseReason == CloseReason.UserClosing)
        {
            e.Cancel = true;
            Hide();
            ToHome();
            return;
        }
        base.OnFormClosing(e);
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            _noticeTimer.Dispose();
            foreach (var r in Recent) { r.Thumb?.Dispose(); r.Full?.Dispose(); }
            foreach (var r in _cache.Values) if (!Recent.Contains(r)) r.Thumb?.Dispose();
            foreach (var f in new[] { _brand, _hero, _body, _small, _key, _head }) f?.Dispose();
        }
        base.Dispose(disposing);
    }

    // ---------------------------------------------------------------- public surface

    /// <summary>A snip just finished: put it first in Recent snips.</summary>
    public void AddSnip(Bitmap img, string? path)
    {
        var item = new RecentSnip
        {
            Path = path,
            When = DateTime.Now,
            Size = img.Size,
            Thumb = MakeThumb(img),
            Full = path == null ? new Bitmap(img) : null,
        };
        if (path != null)
        {
            Recent.RemoveAll(r => string.Equals(r.Path, path, StringComparison.OrdinalIgnoreCase));
            if (_cache.TryGetValue(path, out var old) && old != item) old.Thumb?.Dispose();
            _cache[path] = item;
        }
        Recent.Insert(0, item);

        // Unsaved snips live only in memory; keep the newest few.
        var unsaved = Recent.Where(r => r.Path == null).Skip(MaxUnsaved).ToList();
        foreach (var r in unsaved) { Recent.Remove(r); r.Thumb?.Dispose(); r.Full?.Dispose(); }
        Relayout();
    }

    /// <summary>A short line under the snip target, e.g. "Copied" or why something failed.</summary>
    public void ShowNotice(string text, bool sticky = false)
    {
        _notice = text;
        _noticeTimer.Stop();
        if (!sticky) _noticeTimer.Start();
        Relayout();
    }

    internal string Notice => _notice;

    internal void ToHome() { CurrentPage = Page.Home; _scroll = 0; Relayout(); }

    internal void ToSettings() { CurrentPage = Page.Settings; _scroll = 0; Relayout(); }

    /// <summary>The clickable regions, by id. Tests use this to find where to click.</summary>
    internal Rectangle HitRect(string id) => _hits.FirstOrDefault(h => h.id == id).r;

    internal IReadOnlyList<string> HitIds => _hits.Select(h => h.id).ToList();

    /// <summary>Draw the window into any Graphics (used for screenshots in tests).</summary>
    internal void PaintTo(Graphics g) => Render(g);

    // ---------------------------------------------------------------- recent snips

    private static bool IsImage(string name) =>
        name.EndsWith(".png", StringComparison.OrdinalIgnoreCase) || name.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase) ||
        name.EndsWith(".jpeg", StringComparison.OrdinalIgnoreCase);

    /// <summary>Read the save folder (newest first) and fill in thumbnails in the background.</summary>
    internal Task ReloadRecent()
    {
        int gen = ++_loadGen;
        string folder = _host.Settings.SaveFolder;
        return Task.Run(() =>
        {
            List<(string path, DateTime when)> files = new();
            try
            {
                var dir = new DirectoryInfo(folder);
                if (dir.Exists)
                    files = dir.EnumerateFiles().Where(f => IsImage(f.Name))
                        .OrderByDescending(f => f.LastWriteTimeUtc).Take(MaxRecent)
                        .Select(f => (f.FullName, f.LastWriteTime)).ToList();
            }
            catch (Exception ex) { Log.Write("recent: " + ex.Message); }

            var need = new TaskCompletionSource<List<RecentSnip>>();
            _ui.Post(_ => need.SetResult(gen == _loadGen ? ApplyFileList(files) : new()), null);
            foreach (var item in need.Task.Result)
            {
                if (gen != _loadGen) return;
                Bitmap? thumb = null;
                Size size = default;
                try
                {
                    using var ms = new MemoryStream(File.ReadAllBytes(item.Path!)); // don't keep the file locked
                    using var img = Image.FromStream(ms, false, false);
                    size = img.Size;
                    thumb = MakeThumb(img);
                }
                catch (Exception ex) { Log.Write("thumb: " + ex.Message); }
                _ui.Post(_ =>
                {
                    if (thumb == null) { item.ThumbFailed = true; }
                    else if (item.Thumb == null) { item.Thumb = thumb; item.Size = size; }
                    else thumb.Dispose();
                    if (!IsDisposed) Invalidate();
                }, null);
            }
        });
    }

    /// <summary>UI thread: rebuild the list from the folder, reusing thumbnails we already made. Returns the ones still to load.</summary>
    private List<RecentSnip> ApplyFileList(List<(string path, DateTime when)> files)
    {
        if (IsDisposed) return new();
        var unsaved = Recent.Where(r => r.Path == null).ToList();
        var list = new List<RecentSnip>();
        var need = new List<RecentSnip>();
        foreach (var (path, when) in files)
        {
            if (!_cache.TryGetValue(path, out var item) || (item.When != when && item.Thumb == null && !item.ThumbFailed))
            {
                item = new RecentSnip { Path = path, When = when };
                _cache[path] = item;
            }
            item.When = when;
            if (item.Thumb == null && !item.ThumbFailed) need.Add(item);
            list.Add(item);
        }
        Recent.Clear();
        Recent.AddRange(list.Concat(unsaved).OrderByDescending(r => r.When));
        Relayout();
        return need;
    }

    internal static Bitmap MakeThumb(Image src)
    {
        const int maxW = 480, maxH = 300;
        float k = Math.Min(1f, Math.Min(maxW / (float)src.Width, maxH / (float)src.Height));
        int w = Math.Max(1, (int)(src.Width * k)), h = Math.Max(1, (int)(src.Height * k));
        var t = new Bitmap(w, h, PixelFormat.Format32bppPArgb);
        using var g = Graphics.FromImage(t);
        g.InterpolationMode = InterpolationMode.HighQualityBicubic;
        g.PixelOffsetMode = PixelOffsetMode.HighQuality;
        g.DrawImage(src, new Rectangle(0, 0, w, h));
        return t;
    }

    /// <summary>The full-size image for a recent snip (a copy the caller owns), or null if it's gone.</summary>
    private static Bitmap? LoadFull(RecentSnip r)
    {
        if (r.Full != null) return new Bitmap(r.Full);
        try
        {
            using var ms = new MemoryStream(File.ReadAllBytes(r.Path!));
            using var img = Image.FromStream(ms);
            return new Bitmap(img);
        }
        catch (Exception ex) { Log.Write("open recent: " + ex.Message); return null; }
    }

    internal void MarkUp(RecentSnip r)
    {
        using var img = LoadFull(r);
        if (img == null) { ShowNotice("That snip isn't in the folder anymore."); ReloadRecent(); return; }
        TrayApp.OpenEditor(img, r.Path);
    }

    internal void Copy(RecentSnip r)
    {
        using var img = LoadFull(r);
        if (img == null) { ShowNotice("That snip isn't in the folder anymore."); ReloadRecent(); return; }
        ShowNotice(Output.CopyToClipboard(img, false) ? "Copied to the clipboard." : "Couldn't copy. Another app is holding the clipboard; try again.");
    }

    // ---------------------------------------------------------------- input

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        var id = HitAt(e.Location)?.id ?? "";
        if (id != _hover) { _hover = id; Cursor = id != "" ? Cursors.Hand : Cursors.Default; Relayout(); } // hover adds tile buttons
    }

    protected override void OnMouseLeave(EventArgs e)
    {
        base.OnMouseLeave(e);
        if (_hover != "") { _hover = ""; Relayout(); }
    }

    // Release, not Click: works the same and can be tested without a real mouse.
    protected override void OnMouseUp(MouseEventArgs e)
    {
        base.OnMouseUp(e);
        if (e.Button != MouseButtons.Left) return;
        HitAt(e.Location)?.click?.Invoke();
    }

    protected override void OnMouseWheel(MouseEventArgs e)
    {
        base.OnMouseWheel(e);
        ScrollBy(-e.Delta * R(70) / 120);
    }

    private void ScrollBy(int dy)
    {
        int s = Math.Clamp(_scroll + dy, 0, _maxScroll);
        if (s != _scroll) { _scroll = s; Relayout(); }
    }

    protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
    {
        switch (keyData)
        {
            case Keys.Control | Keys.N: _host.Snip(null); return true;
            case Keys.Escape when CurrentPage == Page.Settings: ToHome(); return true;
            case Keys.PageDown: ScrollBy(_viewport.Height * 3 / 4); return true;
            case Keys.PageUp: ScrollBy(-_viewport.Height * 3 / 4); return true;
            case Keys.Home: ScrollBy(-_scroll); return true;
        }
        return base.ProcessCmdKey(ref msg, keyData);
    }

    private (Rectangle r, string id, Action? click)? HitAt(Point p)
    {
        // Later regions sit on top (buttons drawn over a tile), so search from the end.
        for (int i = _hits.Count - 1; i >= 0; i--)
        {
            var h = _hits[i];
            if (!h.r.Contains(p)) continue;
            if (!h.id.StartsWith("hdr") && h.r.IntersectsWith(_viewport) && !_viewport.Contains(p)) continue; // scrolled out of view
            return h;
        }
        return null;
    }

    // ---------------------------------------------------------------- layout + paint (one pass does both)

    private void Relayout()
    {
        if (IsDisposed || _body == null) return;
        Render(null);
        Invalidate();
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (_body == null) return;
        Render(e.Graphics);
    }

    /// <summary>
    /// Lays out the page and, when g is given, draws it. Doing both in one place means what you see
    /// and where you can click can never drift apart.
    /// </summary>
    private void Render(Graphics? g)
    {
        _hits.Clear();
        int W = ClientSize.Width, H = ClientSize.Height, pad = R(28);
        if (g != null)
        {
            g.Clear(Theme.Surface);
            g.SmoothingMode = SmoothingMode.AntiAlias;
        }

        // Header: wordmark on the left, settings (or back) on the right.
        int hy = R(18);
        if (CurrentPage == Page.Home)
        {
            if (g != null)
            {
                DrawMark(g, new Rectangle(pad, hy + R(4), R(22), R(22)));
                Theme.DrawText(g, "Snip Pro", _brand, new Rectangle(pad + R(32), hy, R(200), R(30)), Theme.Text, TextFormatFlags.VerticalCenter);
            }
            var gear = new Rectangle(W - pad - R(104), hy, R(104), R(30));
            Hit(gear, "hdr.settings", ToSettings);
            if (g != null) GhostButton(g, gear, "Settings", "hdr.settings");
        }
        else
        {
            var back = new Rectangle(pad - R(10), hy, R(96), R(30));
            Hit(back, "hdr.back", ToHome);
            if (g != null)
            {
                if (_hover == "hdr.back") Fill(g, back, Theme.SurfaceHover, R(6));
                using var pen = new Pen(_hover == "hdr.back" ? Theme.Text : Theme.TextDim, 1.8f * _s) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
                float cx = back.X + R(16), cy = back.Y + back.Height / 2f, a = R(5);
                g.DrawLines(pen, new[] { new PointF(cx + a / 2f, cy - a), new PointF(cx - a / 2f, cy), new PointF(cx + a / 2f, cy + a) });
                Theme.DrawText(g, "Back", _body, new Rectangle(back.X + R(30), back.Y, R(60), back.Height), Theme.Text, TextFormatFlags.VerticalCenter);
                Theme.DrawText(g, "Settings", _brand, new Rectangle(back.Right + R(8), hy, R(200), R(30)), Theme.Text, TextFormatFlags.VerticalCenter);
            }
        }

        int top = hy + R(50);
        if (CurrentPage == Page.Home) RenderHome(g, W, H, pad, top);
        else RenderSettings(g, W, H, pad, top);
    }

    private void RenderHome(Graphics? g, int W, int H, int pad, int top)
    {
        var st = _host.Settings;

        // The snip target: a selection frame you click. It's the app's one big move.
        var target = new Rectangle(pad, top, W - pad * 2, R(132));
        Hit(target, "snip", () => _host.Snip(null));
        if (g != null)
        {
            bool hot = _hover == "snip";
            if (hot) Fill(g, target, Color.FromArgb(0x0A, 0x14, 0x24), R(4));
            if (hot)
            {
                using var dash = new Pen(Color.FromArgb(150, Theme.Signal), Math.Max(1f, _s)) { DashPattern = new[] { 4f, 4f } };
                g.DrawRectangle(dash, target.X, target.Y, target.Width - 1, target.Height - 1);
            }
            DrawCorners(g, target, hot ? R(26) : R(22), Math.Max(2.5f, 2.5f * _s));

            int tx = target.X + R(36);
            Theme.DrawText(g, "New snip", _hero, new Rectangle(tx, target.Y + R(30), R(360), R(40)), Theme.Text);
            Theme.DrawText(g, "Drag across anything on screen. It's on your clipboard when you let go.", _body,
                new Rectangle(tx, target.Y + R(78), target.Width - R(72), R(22)), Theme.TextDim, TextFormatFlags.EndEllipsis);

            var hk = Hotkey.Parse(st.HotkeySnip);
            var keys = (hk?.ToString() ?? "Ctrl+N").Split('+');
            int kx = target.Right - R(32);
            for (int i = keys.Length - 1; i >= 0; i--)
            {
                int kw = TextRenderer.MeasureText(g, keys[i], _key, Size.Empty, TextFormatFlags.NoPadding).Width + R(20);
                kx -= kw;
                var kr = new Rectangle(kx, target.Y + R(34), kw, R(30));
                Fill(g, kr, Theme.SurfaceActive, R(6));
                Outline(g, kr, Theme.Edge, R(6));
                Theme.DrawText(g, keys[i], _key, kr, Theme.Text, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
                kx -= R(6);
            }
        }

        // Mode switch + open folder.
        int my = target.Bottom + R(18);
        var modes = new[] { (SnipMode.Rectangle, "Rectangle"), (SnipMode.Window, "Window"), (SnipMode.FullScreen, "Full screen") };
        int segW = R(112), segH = R(34);
        var seg = new Rectangle(pad, my, segW * modes.Length, segH);
        if (g != null) { Fill(g, seg, Theme.Surface, R(8)); Outline(g, seg, Theme.Edge, R(8)); }
        for (int i = 0; i < modes.Length; i++)
        {
            var (mode, label) = modes[i];
            var r = new Rectangle(seg.X + i * segW, my, segW, segH);
            string id = "mode." + mode;
            Hit(r, id, () => { st.Mode = mode; _host.SettingsChanged(); Relayout(); });
            if (g == null) continue;
            bool on = st.Mode == mode;
            var inner = Rectangle.Inflate(r, -R(3), -R(3));
            if (on) Fill(g, inner, Theme.SurfaceActive, R(6));
            else if (_hover == id) Fill(g, inner, Theme.SurfaceHover, R(6));
            Theme.DrawText(g, label, _body, r, on ? Theme.Text : Theme.TextDim, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
            if (on)
            {
                using var bar = new SolidBrush(Theme.Signal);
                g.FillRectangle(bar, inner.X + inner.Width / 2 - R(10), inner.Bottom - R(3), R(20), Math.Max(2, R(2)));
            }
        }
        var folderBtn = new Rectangle(W - pad - R(124), my, R(124), segH);
        Hit(folderBtn, "folder", () => { Directory.CreateDirectory(st.SaveFolder); Output.Open(st.SaveFolder); });
        if (g != null) GhostButton(g, folderBtn, "Open folder", "folder");

        // Notice line (copied, errors).
        int ry = seg.Bottom + R(30);
        if (_notice != "")
        {
            var nr = new Rectangle(pad, seg.Bottom + R(14), W - pad * 2, R(34));
            Hit(nr, "notice", () => { _notice = ""; Relayout(); });
            if (g != null)
            {
                Fill(g, nr, Color.FromArgb(0x0A, 0x14, 0x24), R(6));
                using var bar = new SolidBrush(Theme.Signal);
                g.FillRectangle(bar, nr.X, nr.Y + R(8), Math.Max(2, R(3)), nr.Height - R(16));
                Theme.DrawText(g, _notice, _body, new Rectangle(nr.X + R(16), nr.Y, nr.Width - R(32), nr.Height), Theme.Text, TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
            }
            ry = nr.Bottom + R(22);
        }

        // Recent snips.
        if (g != null)
        {
            Theme.DrawText(g, "Recent snips", _head, new Rectangle(pad, ry, R(300), R(22)), Theme.Text, TextFormatFlags.VerticalCenter);
            if (!st.AutoSave)
                Theme.DrawText(g, "Saving is off, so only this session's snips show here.", _small,
                    new Rectangle(pad + R(120), ry, W - pad * 2 - R(120), R(22)), Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.Right | TextFormatFlags.EndEllipsis);
        }

        int footH = R(40);
        _viewport = new Rectangle(0, ry + R(34), W, Math.Max(0, H - (ry + R(34)) - footH));
        if (g != null)
        {
            string key = Hotkey.Parse(st.HotkeySnip)?.ToString() ?? "your shortcut";
            Theme.DrawText(g, $"Closing this window keeps {key} ready. Quit from Settings.", _small,
                new Rectangle(pad, H - footH, W - pad * 2, footH - R(8)), Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        }

        if (Recent.Count == 0)
        {
            _maxScroll = 0; _scroll = 0;
            if (g != null)
            {
                string key = Hotkey.Parse(st.HotkeySnip)?.ToString() ?? "Ctrl+N";
                Theme.DrawText(g, $"No snips yet. Press {key} or click New snip, and they'll show up here.", _body,
                    new Rectangle(pad, _viewport.Y + R(8), W - pad * 2, R(24)), Theme.TextDim, TextFormatFlags.EndEllipsis);
            }
            return;
        }

        int gap = R(16), minTile = R(176);
        int avail = W - pad * 2;
        int cols = Math.Max(2, (avail + gap) / (minTile + gap));
        int tileW = (avail - gap * (cols - 1)) / cols;
        int imgH = (int)(tileW * 0.62f), capH = R(30), tileH = imgH + capH;
        int rows = (Recent.Count + cols - 1) / cols;
        int contentH = rows * tileH + (rows - 1) * gap + R(8);
        _maxScroll = Math.Max(0, contentH - _viewport.Height);
        _scroll = Math.Clamp(_scroll, 0, _maxScroll);

        GraphicsState? saved = null;
        if (g != null) { saved = g.Save(); g.SetClip(_viewport); }
        for (int i = 0; i < Recent.Count; i++)
        {
            var item = Recent[i];
            int c = i % cols, rr = i / cols;
            var tile = new Rectangle(pad + c * (tileW + gap), _viewport.Y + rr * (tileH + gap) - _scroll, tileW, tileH);
            if (tile.Bottom < _viewport.Y || tile.Y > _viewport.Bottom) continue;
            var img = new Rectangle(tile.X, tile.Y, tileW, imgH);
            string id = "tile." + i;
            Hit(img, id, () => MarkUp(item));
            bool hot = _hover.StartsWith(id);

            // Hover actions sit on top of the picture.
            int copyW = TextRenderer.MeasureText("Copy", _small).Width + R(20);
            var copyR = new Rectangle(img.Right - R(8) - copyW, img.Bottom - R(8) - R(28), copyW, R(28));
            string showText = "Show in folder";
            int showW = TextRenderer.MeasureText(showText, _small).Width + R(20);
            if (copyW + showW + R(22) > img.Width) { showText = "Folder"; showW = TextRenderer.MeasureText(showText, _small).Width + R(20); }
            Rectangle? showR = item.Path != null ? new Rectangle(copyR.X - R(6) - showW, copyR.Y, showW, R(28)) : null;
            if (hot)
            {
                Hit(copyR, id + ".copy", () => Copy(item));
                if (showR is { } sr) Hit(sr, id + ".show", () => Output.Reveal(item.Path!));
            }

            if (g == null) continue;
            Fill(g, img, Theme.SurfaceHover, R(8));
            if (item.Thumb != null)
            {
                var t = item.Thumb;
                var inner = Rectangle.Inflate(img, -R(6), -R(6));
                float k = Math.Min(inner.Width / (float)t.Width, inner.Height / (float)t.Height);
                int w = (int)(t.Width * k), h = (int)(t.Height * k);
                var dst = new Rectangle(inner.X + (inner.Width - w) / 2, inner.Y + (inner.Height - h) / 2, w, h);
                g.InterpolationMode = InterpolationMode.HighQualityBilinear;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.DrawImage(t, dst);
            }
            else if (item.ThumbFailed)
            {
                Theme.DrawText(g, "Can't preview", _small, img, Theme.TextDim, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
            }
            if (hot)
            {
                using var pen = new Pen(Theme.Signal, Math.Max(1.5f, 1.5f * _s));
                using var path = Theme.Rounded(new RectangleF(img.X + 0.5f, img.Y + 0.5f, img.Width - 1, img.Height - 1), R(8));
                g.DrawPath(pen, path);
                PillButton(g, copyR, "Copy", id + ".copy");
                if (showR is { } sr2) PillButton(g, sr2, showText, id + ".show");
            }
            var cap = new Rectangle(tile.X + R(2), img.Bottom + R(6), tileW - R(4), R(20));
            Theme.DrawText(g, When(item.When), _small, cap, Theme.Text, TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
            string right = item.Path == null ? "Not saved" : item.Size.IsEmpty ? "" : $"{item.Size.Width} × {item.Size.Height}";
            Theme.DrawText(g, right, _small, cap, Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.Right);
        }
        if (g != null) { g.Restore(saved!); DrawScrollbar(g, contentH); }
    }

    private void RenderSettings(Graphics? g, int W, int H, int pad, int top)
    {
        var st = _host.Settings;
        string snipKey = Hotkey.Parse(st.HotkeySnip)?.ToString() ?? "your shortcut";
        void Changed() { _host.SettingsChanged(); Relayout(); }

        var rows = new List<(string? group, string id, string label, string sub, bool? on, string? button, Action act)>
        {
            ("After you snip", "set.autosave", "Save snips automatically", "Every snip is also saved as a PNG.", st.AutoSave,
                null, () => { st.AutoSave = !st.AutoSave; Changed(); }),
            (null, "set.folder", "Save to", st.SaveFolder, null, "Change", ChooseFolder),
            (null, "set.markup", "Open markup after each snip", "Go straight to the pen, arrows and crop.", st.OpenMarkup,
                null, () => { st.OpenMarkup = !st.OpenMarkup; Changed(); }),
            (null, "set.preview", "Show a preview in the corner", "A small card after each snip, with Mark up and Show in folder.", st.ShowPreview,
                null, () => { st.ShowPreview = !st.ShowPreview; Changed(); }),
            ("Keys", "set.shortcuts", "Keyboard shortcuts", $"New snip: {snipKey}", null, "Change", _host.OpenShortcuts),
            (null, "set.prtsc", "Print Screen key also snips", "Takes over the Print Screen key too.", st.PrintScreen,
                null, () => { st.PrintScreen = !st.PrintScreen; Changed(); }),
            ("Snip Pro", "set.startup", "Start with Windows", $"Keeps {snipKey} working after you restart.", _host.StartupOn,
                null, () => { _host.ToggleStartup(); Relayout(); }),
        };
        if (!Autostart.IsPackaged)
            rows.Add((null, "set.admin", "Work over admin windows", "Restarts Snip Pro with admin rights so it can snip over elevated apps.", Autostart.IsElevated,
                null, _host.ToggleAdmin));
        rows.Add((null, "set.tray", "Show icon in the notification area", "A small icon by the clock, for quick access.", st.ShowTrayIcon,
            null, () => { st.ShowTrayIcon = !st.ShowTrayIcon; Changed(); }));
        rows.Add((null, "set.log", "Log file", "What Snip Pro did, for when something goes wrong.", null, "Open",
            () => Output.Open(Path.Combine(Log.Dir, "snip.log"))));
        rows.Add((null, "set.quit", "Quit Snip Pro", $"{snipKey} goes back to Windows until you open Snip Pro again.", null, "Quit", _host.Quit));

        _viewport = new Rectangle(0, top, W, H - top);
        int y = top + R(4) - _scroll;
        int rowH = R(62);
        int x0 = pad, x1 = W - pad;
        GraphicsState? saved = null;
        if (g != null) { saved = g.Save(); g.SetClip(_viewport); }
        using var line = g != null ? new Pen(Theme.Edge, 1) : null;
        bool firstInGroup = true;
        foreach (var row in rows)
        {
            if (row.group != null)
            {
                if (y > top + R(10)) y += R(18);
                if (g != null) Theme.DrawText(g, row.group, _head, new Rectangle(x0, y, R(300), R(24)), Theme.Signal, TextFormatFlags.VerticalCenter);
                y += R(32);
                firstInGroup = true;
            }
            var r = new Rectangle(x0, y, x1 - x0, rowH);
            if (g != null && !firstInGroup) g.DrawLine(line!, x0, y, x1, y);
            firstInGroup = false;

            Rectangle control;
            if (row.on is bool on)
            {
                control = new Rectangle(x1 - R(46), r.Y + (rowH - R(24)) / 2, R(46), R(24));
                Hit(r, row.id, row.act); // the whole row toggles
                if (g != null)
                {
                    if (_hover == row.id) Fill(g, new Rectangle(r.X - R(10), r.Y + R(3), r.Width + R(20), r.Height - R(6)), Theme.SurfaceHover, R(8));
                    DrawSwitch(g, control, on);
                }
            }
            else
            {
                int bw = TextRenderer.MeasureText(row.button, _body).Width + R(32);
                control = new Rectangle(x1 - bw, r.Y + (rowH - R(32)) / 2, bw, R(32));
                Hit(control, row.id, row.act);
                if (g != null) GhostButton(g, control, row.button!, row.id, outlined: true);
            }
            if (g != null)
            {
                int tw = control.X - x0 - R(20);
                Theme.DrawText(g, row.label, _body, new Rectangle(x0, r.Y + R(11), tw, R(20)), Theme.Text, TextFormatFlags.EndEllipsis);
                Theme.DrawText(g, row.sub, _small, new Rectangle(x0, r.Y + R(33), tw, R(18)), Theme.TextDim,
                    row.id == "set.folder" ? TextFormatFlags.PathEllipsis : TextFormatFlags.EndEllipsis);
            }
            y += rowH;
        }
        y += R(24);
        int contentH = y + _scroll - top;
        _maxScroll = Math.Max(0, contentH - _viewport.Height);
        if (_scroll > _maxScroll) { _scroll = _maxScroll; }
        if (g != null) { g.Restore(saved!); DrawScrollbar(g, contentH); }
    }

    private void ChooseFolder()
    {
        var st = _host.Settings;
        using var dlg = new FolderBrowserDialog { SelectedPath = st.SaveFolder, Description = "Save snips to", UseDescriptionForTitle = true };
        if (dlg.ShowDialog(this) == DialogResult.OK)
        {
            st.SaveFolder = dlg.SelectedPath;
            _host.SettingsChanged();
            ReloadRecent();
            Relayout();
        }
    }

    // ---------------------------------------------------------------- drawing helpers

    private void Hit(Rectangle r, string id, Action? click) => _hits.Add((r, id, click));

    private static string When(DateTime t)
    {
        var today = DateTime.Today;
        string time = t.ToString("h:mm tt", System.Globalization.CultureInfo.InvariantCulture);
        if (t.Date == today) return "Today, " + time;
        if (t.Date == today.AddDays(-1)) return "Yesterday, " + time;
        return t.ToString(t.Year == today.Year ? "MMM d" : "MMM d, yyyy", System.Globalization.CultureInfo.InvariantCulture) + ", " + time;
    }

    private static void Fill(Graphics g, Rectangle r, Color c, int radius)
    {
        using var b = new SolidBrush(c);
        using var p = Theme.Rounded(r, radius);
        g.FillPath(b, p);
    }

    private static void Outline(Graphics g, Rectangle r, Color c, int radius)
    {
        using var pen = new Pen(c, 1);
        using var p = Theme.Rounded(new RectangleF(r.X + 0.5f, r.Y + 0.5f, r.Width - 1, r.Height - 1), radius);
        g.DrawPath(pen, p);
    }

    private void GhostButton(Graphics g, Rectangle r, string text, string id, bool outlined = false)
    {
        bool hot = _hover == id;
        if (hot) Fill(g, r, Theme.SurfaceActive, R(6));
        if (outlined) Outline(g, r, hot ? Color.FromArgb(0x44, 0x44, 0x4A) : Theme.Edge, R(6));
        Theme.DrawText(g, text, _body, r, hot ? Theme.Text : outlined ? Theme.Text : Theme.TextDim, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
    }

    private void PillButton(Graphics g, Rectangle r, string text, string id)
    {
        Fill(g, r, _hover == id ? Theme.Signal : Color.FromArgb(230, 0x10, 0x10, 0x12), R(6));
        Theme.DrawText(g, text, _small, r, _hover == id ? Theme.SignalInk : Theme.Text, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
    }

    private void DrawSwitch(Graphics g, Rectangle r, bool on)
    {
        Fill(g, r, on ? Theme.Signal : Theme.SurfaceActive, r.Height / 2);
        if (!on) Outline(g, r, Color.FromArgb(0x3A, 0x3A, 0x3F), r.Height / 2);
        int d = r.Height - R(8);
        var knob = new Rectangle(on ? r.Right - R(4) - d : r.X + R(4), r.Y + R(4), d, d);
        using var b = new SolidBrush(on ? Theme.SignalInk : Theme.TextDim);
        g.FillEllipse(b, knob);
    }

    private void DrawScrollbar(Graphics g, int contentH)
    {
        if (_maxScroll <= 0 || _viewport.Height <= 0) return;
        int trackH = _viewport.Height - R(8);
        int thumbH = Math.Max(R(30), trackH * _viewport.Height / Math.Max(1, contentH));
        int y = _viewport.Y + R(4) + (trackH - thumbH) * _scroll / _maxScroll;
        Fill(g, new Rectangle(ClientSize.Width - R(9), y, R(4), thumbH), Color.FromArgb(0x3A, 0x3A, 0x3F), R(2));
    }

    /// <summary>Corner brackets: the same marks as the overlay selection and the app icon.</summary>
    private static void DrawCorners(Graphics g, Rectangle r, int arm, float w)
    {
        using var pen = new Pen(Theme.Signal, w) { StartCap = LineCap.Square, EndCap = LineCap.Square, LineJoin = LineJoin.Miter };
        float h = w / 2, a = r.X + h, b = r.Right - h, t = r.Y + h, u = r.Bottom - h;
        g.DrawLines(pen, new[] { new PointF(a, t + arm), new PointF(a, t), new PointF(a + arm, t) });
        g.DrawLines(pen, new[] { new PointF(b - arm, t), new PointF(b, t), new PointF(b, t + arm) });
        g.DrawLines(pen, new[] { new PointF(b, u - arm), new PointF(b, u), new PointF(b - arm, u) });
        g.DrawLines(pen, new[] { new PointF(a + arm, u), new PointF(a, u), new PointF(a, u - arm) });
    }

    private void DrawMark(Graphics g, Rectangle r)
    {
        DrawCorners(g, r, r.Width / 3, Math.Max(2f, 2f * _s));
        using var dot = new SolidBrush(Theme.Text);
        float d = r.Width * 0.24f;
        g.FillEllipse(dot, r.X + (r.Width - d) / 2f, r.Y + (r.Height - d) / 2f, d, d);
    }
}
