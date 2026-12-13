using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using static SnipPro.Native;

namespace SnipPro;

/// <summary>
/// Full-desktop overlay showing a frozen copy of the screen. Everything is painted by hand
/// (no child controls) so it behaves identically across monitors with different DPI.
/// </summary>
internal sealed class OverlayForm : Form
{
    public sealed record Result(Bitmap Image, bool Transparent, Rectangle ScreenRect);

    public event Action<Result>? Completed;
    public event Action? Cancelled;
    public event Action<SnipMode>? ModeChanged;

    private readonly Bitmap _shot, _dim;
    private readonly Rectangle _virt;           // virtual-screen bounds (screen coords)
    private readonly List<Rectangle> _windows;  // client coords, front to back
    private SnipMode _mode;
    private bool _done;

    // interaction state (client coords)
    private bool _dragging;
    private Point _start, _mouse = new(-100, -100);
    private Rectangle _sel;
    private readonly List<Point> _path = new();
    private Rectangle _hoverWin;
    private int _hoverBtn = -1;

    // toolbar
    private readonly float _s;
    private Rectangle _bar;
    private readonly Rectangle[] _btn = new Rectangle[4];
    private static readonly SnipMode[] BtnModes = { SnipMode.Rectangle, SnipMode.Window, SnipMode.FullScreen };
    private static readonly string[] BtnNames = { "Rectangle", "Window", "Full screen", "Cancel  Esc" };
    private readonly Font _hintFont, _pillFont;

    private List<Rectangle> _lastDecor = new();
    private readonly System.Windows.Forms.Timer _idle = new() { Interval = 5000 };
    private DateTime _lastActivity = DateTime.UtcNow;

    public OverlayForm(Bitmap shot, Rectangle virt, List<Rectangle> windowsScreen, SnipMode mode)
    {
        _shot = shot;
        _virt = virt;
        _mode = mode == SnipMode.Window ? SnipMode.Window : SnipMode.Rectangle;
        _windows = windowsScreen.Select(r => { r.Offset(-virt.X, -virt.Y); return r; }).ToList();

        _dim = new Bitmap(shot.Width, shot.Height, PixelFormat.Format32bppPArgb);
        using (var g = Graphics.FromImage(_dim))
        {
            g.CompositingMode = CompositingMode.SourceCopy;
            g.DrawImageUnscaled(shot, 0, 0);
            g.CompositingMode = CompositingMode.SourceOver;
            using var b = new SolidBrush(Color.FromArgb(Theme.DimAlpha, 0, 0, 0));
            g.FillRectangle(b, 0, 0, shot.Width, shot.Height);
        }

        var cursor = CursorPos();
        _s = ScaleAt(cursor);
        _hintFont = new Font(Theme.FontFamily, 14f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _pillFont = new Font(Theme.FontFamilyStrong, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        LayoutToolbar(cursor);

        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        TopMost = true;
        StartPosition = FormStartPosition.Manual;
        AutoScaleMode = AutoScaleMode.None;
        Bounds = virt;
        Cursor = Cursors.Cross;
        BackColor = Color.Black;
        KeyPreview = true;
        Text = "Snip Pro";
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.Opaque, true);

        _idle.Tick += (_, _) => { if ((DateTime.UtcNow - _lastActivity).TotalSeconds > 120) Cancel(); };
        _idle.Start();
    }

    protected override CreateParams CreateParams
    {
        get { var cp = base.CreateParams; cp.ExStyle |= WS_EX_TOOLWINDOW | WS_EX_TOPMOST; return cp; }
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        SetWindowPos(Handle, HWND_TOPMOST, _virt.X, _virt.Y, _virt.Width, _virt.Height, SWP_SHOWWINDOW);
        SetForegroundWindow(Handle);
        Activate();
        var c = PointToClient(CursorPos());
        UpdateHover(c);
        RefreshDecor();
    }

    protected override void WndProc(ref Message m)
    {
        // One window spans every monitor; never let WinForms resize it when it crosses a DPI boundary.
        if (m.Msg == WM_DPICHANGED) { m.Result = IntPtr.Zero; return; }
        base.WndProc(ref m);
    }

    // ---------- layout ----------

    private void LayoutToolbar(Point cursorScreen)
    {
        var mon = Screen.FromPoint(cursorScreen).Bounds;
        mon.Offset(-_virt.X, -_virt.Y);
        int b = R(40), gap = R(4), pad = R(6), sep = R(13);
        int hintW = R(150);
        int w = pad + 3 * b + 2 * gap + sep + b + R(14) + hintW + pad;
        int h = b + pad * 2;
        _bar = new Rectangle(mon.X + (mon.Width - w) / 2, mon.Y + R(18), w, h);
        int x = _bar.X + pad, y = _bar.Y + pad;
        for (int i = 0; i < 3; i++) { _btn[i] = new Rectangle(x, y, b, b); x += b + gap; }
        x += sep - gap;
        _btn[3] = new Rectangle(x, y, b, b);
    }

    private Rectangle HintRect => Rectangle.FromLTRB(_btn[3].Right + R(14), _bar.Y, _bar.Right - R(6), _bar.Bottom);

    private int R(float v) => (int)Math.Round(v * _s);

    // ---------- input ----------

    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (e.KeyCode == Keys.Escape) Cancel();
        base.OnKeyDown(e);
    }

    public void Cancel()
    {
        if (_done) return;
        _done = true;
        Cancelled?.Invoke();
        Close();
    }

    protected override void OnMouseDown(MouseEventArgs e)
    {
        _lastActivity = DateTime.UtcNow;
        if (e.Button == MouseButtons.Right) { Cancel(); return; }
        if (e.Button != MouseButtons.Left) return;

        int hit = HitButton(e.Location);
        if (hit >= 0) { PressButton(hit); return; }
        if (_bar.Contains(e.Location)) return;

        switch (_mode)
        {
            case SnipMode.Rectangle:
                _dragging = true; _start = e.Location; _sel = Rectangle.Empty;
                break;
            case SnipMode.Freeform:
                _dragging = true; _path.Clear(); _path.Add(e.Location);
                break;
        }
        RefreshDecor();
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        _lastActivity = DateTime.UtcNow;
        var p = Clamp(e.Location);

        if (_dragging && _mode == SnipMode.Rectangle)
        {
            _sel = Rectangle.FromLTRB(Math.Min(_start.X, p.X), Math.Min(_start.Y, p.Y), Math.Max(_start.X, p.X) + 1, Math.Max(_start.Y, p.Y) + 1);
        }
        else if (_dragging && _mode == SnipMode.Freeform)
        {
            var last = _path[^1];
            if (Math.Abs(last.X - p.X) + Math.Abs(last.Y - p.Y) >= 2)
            {
                _path.Add(p);
                var seg = Rectangle.FromLTRB(Math.Min(last.X, p.X), Math.Min(last.Y, p.Y), Math.Max(last.X, p.X) + 1, Math.Max(last.Y, p.Y) + 1);
                Invalidate(Rectangle.Inflate(seg, R(4), R(4)));
            }
        }
        _mouse = p;
        UpdateHover(p);
        RefreshDecor();
    }

    protected override void OnMouseUp(MouseEventArgs e)
    {
        _lastActivity = DateTime.UtcNow;
        if (e.Button != MouseButtons.Left) return;

        if (_mode == SnipMode.Rectangle && _dragging)
        {
            _dragging = false;
            if (_sel.Width >= 3 && _sel.Height >= 3) { Finish(Crop(_sel), false, _sel); return; }
            _sel = Rectangle.Empty;
        }
        else if (_mode == SnipMode.Freeform && _dragging)
        {
            _dragging = false;
            if (_path.Count >= 3)
            {
                var bounds = PathBounds();
                if (bounds.Width >= 3 && bounds.Height >= 3) { Finish(CropFreeform(bounds), true, bounds); return; }
            }
            Invalidate();
            _path.Clear();
        }
        else if (_mode == SnipMode.Window && !_bar.Contains(e.Location) && !_hoverWin.IsEmpty)
        {
            var r = Rectangle.Intersect(_hoverWin, ClientRectangle);
            if (r.Width > 0 && r.Height > 0) { Finish(Crop(r), false, r); return; }
        }
        RefreshDecor();
    }

    private void PressButton(int i)
    {
        if (i == 3) { Cancel(); return; }
        var m = BtnModes[i];
        if (m == SnipMode.FullScreen)
        {
            var all = new Rectangle(Point.Empty, _shot.Size);
            Finish(Crop(all), false, all);
            return;
        }
        _mode = m;
        _dragging = false; _sel = Rectangle.Empty; _path.Clear();
        ModeChanged?.Invoke(m);
        UpdateHover(_mouse);
        Invalidate();
    }

    private int HitButton(Point p)
    {
        for (int i = 0; i < _btn.Length; i++) if (_btn[i].Contains(p)) return i;
        return -1;
    }

    private void UpdateHover(Point p)
    {
        int hb = HitButton(p);
        if (hb != _hoverBtn) { _hoverBtn = hb; Invalidate(_bar); }
        Cursor = hb >= 0 ? Cursors.Hand : Cursors.Cross;

        if (_mode == SnipMode.Window)
        {
            var w = Rectangle.Empty;
            if (!_bar.Contains(p))
            {
                foreach (var r in _windows) if (r.Contains(p)) { w = r; break; }
                if (w.IsEmpty) { var mon = Screen.FromPoint(new Point(p.X + _virt.X, p.Y + _virt.Y)).Bounds; mon.Offset(-_virt.X, -_virt.Y); w = mon; }
            }
            if (w != _hoverWin)
            {
                if (!_hoverWin.IsEmpty) Invalidate(Rectangle.Inflate(_hoverWin, R(4), R(4)));
                _hoverWin = w;
                if (!w.IsEmpty) Invalidate(Rectangle.Inflate(w, R(4), R(4)));
            }
        }
        else if (!_hoverWin.IsEmpty)
        {
            Invalidate(Rectangle.Inflate(_hoverWin, R(4), R(4)));
            _hoverWin = Rectangle.Empty;
        }
    }

    private Point Clamp(Point p) => new(Math.Clamp(p.X, 0, ClientSize.Width - 1), Math.Clamp(p.Y, 0, ClientSize.Height - 1));

    // ---------- output ----------

    private void Finish(Bitmap image, bool transparent, Rectangle clientRect)
    {
        if (_done) { image.Dispose(); return; }
        _done = true;
        var screen = clientRect; screen.Offset(_virt.X, _virt.Y);
        Hide();
        Completed?.Invoke(new Result(image, transparent, screen));
        Close();
    }

    private Bitmap Crop(Rectangle r)
    {
        r = Rectangle.Intersect(r, new Rectangle(Point.Empty, _shot.Size));
        var bmp = new Bitmap(r.Width, r.Height, PixelFormat.Format32bppArgb);
        using var g = Graphics.FromImage(bmp);
        g.CompositingMode = CompositingMode.SourceCopy;
        g.DrawImage(_shot, new Rectangle(0, 0, r.Width, r.Height), r, GraphicsUnit.Pixel);
        return bmp;
    }

    private Rectangle PathBounds()
    {
        int l = int.MaxValue, t = int.MaxValue, rr = int.MinValue, b = int.MinValue;
        foreach (var p in _path) { l = Math.Min(l, p.X); t = Math.Min(t, p.Y); rr = Math.Max(rr, p.X); b = Math.Max(b, p.Y); }
        return Rectangle.Intersect(Rectangle.FromLTRB(l, t, rr + 1, b + 1), new Rectangle(Point.Empty, _shot.Size));
    }

    private Bitmap CropFreeform(Rectangle bounds)
    {
        var bmp = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format32bppArgb);
        using var g = Graphics.FromImage(bmp);
        g.Clear(Color.Transparent);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        using var path = new GraphicsPath();
        path.AddPolygon(_path.Select(p => new Point(p.X - bounds.X, p.Y - bounds.Y)).ToArray());
        using var brush = new TextureBrush(_shot, WrapMode.Clamp, bounds);
        g.FillPath(brush, path);
        return bmp;
    }

    // ---------- painting ----------

    /// <summary>Repaint only what moved: the selection edge, the size readout, the crosshair and the toolbar.</summary>
    private void RefreshDecor()
    {
        foreach (var r in _lastDecor) Invalidate(r);
        var now = new List<Rectangle>();
        int pad = R(4);

        if (_mode == SnipMode.Rectangle && !_sel.IsEmpty)
        {
            now.Add(Rectangle.Inflate(_sel, pad, pad));
            now.Add(Rectangle.Inflate(PillRect(_sel), 2, 2));
        }
        if (ShowCrosshair)
        {
            now.Add(new Rectangle(0, _mouse.Y, ClientSize.Width, 1));
            now.Add(new Rectangle(_mouse.X, 0, 1, ClientSize.Height));
        }
        if (_mode == SnipMode.Window && !_hoverWin.IsEmpty)
            now.Add(Rectangle.Inflate(PillRect(_hoverWin), 2, 2));
        now.Add(_bar);

        foreach (var r in now) Invalidate(r);
        _lastDecor = now;
    }

    private bool ShowCrosshair => false; // no full-screen guide lines

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        var clip = e.ClipRectangle;

        g.CompositingMode = CompositingMode.SourceCopy;
        g.InterpolationMode = InterpolationMode.NearestNeighbor;
        g.PixelOffsetMode = PixelOffsetMode.Half;
        g.DrawImage(_dim, clip, clip, GraphicsUnit.Pixel);

        Rectangle bright = _mode switch
        {
            SnipMode.Rectangle => _sel,
            SnipMode.Window => _hoverWin,
            _ => Rectangle.Empty,
        };
        var lit = Rectangle.Intersect(bright, clip);
        if (lit.Width > 0 && lit.Height > 0) g.DrawImage(_shot, lit, lit, GraphicsUnit.Pixel);

        g.CompositingMode = CompositingMode.SourceOver;
        g.PixelOffsetMode = PixelOffsetMode.Default;

        if (!bright.IsEmpty) DrawFrame(g, bright);

        if (_mode == SnipMode.Freeform && _path.Count >= 2)
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using var pen = new Pen(Theme.Signal, Math.Max(2f, 2f * _s)) { LineJoin = LineJoin.Round, StartCap = LineCap.Round, EndCap = LineCap.Round };
            g.DrawLines(pen, _path.ToArray());
            g.SmoothingMode = SmoothingMode.None;
        }

        if (ShowCrosshair)
        {
            using var pen = new Pen(Color.FromArgb(150, Theme.Signal), 1);
            g.DrawLine(pen, 0, _mouse.Y, ClientSize.Width, _mouse.Y);
            g.DrawLine(pen, _mouse.X, 0, _mouse.X, ClientSize.Height);
        }

        if (clip.IntersectsWith(_bar)) DrawToolbar(g);
    }

    /// <summary>Thin amber edge plus heavier corner marks, the same shape as the tray icon.</summary>
    private void DrawFrame(Graphics g, Rectangle r)
    {
        using (var edge = new Pen(Theme.Signal, 1))
            g.DrawRectangle(edge, r.X - 1, r.Y - 1, r.Width + 1, r.Height + 1);

        int t = Math.Max(3, R(3)), arm = Math.Min(R(16), Math.Min(r.Width, r.Height) / 2 + t);
        using var b = new SolidBrush(Theme.Signal);
        int l = r.X - t, tp = r.Y - t, rt = r.Right, bm = r.Bottom;
        g.FillRectangle(b, l, tp, arm, t); g.FillRectangle(b, l, tp, t, arm);
        g.FillRectangle(b, rt + t - arm, tp, arm, t); g.FillRectangle(b, rt, tp, t, arm);
        g.FillRectangle(b, l, bm, arm, t); g.FillRectangle(b, l, bm + t - arm, t, arm);
        g.FillRectangle(b, rt + t - arm, bm, arm, t); g.FillRectangle(b, rt, bm + t - arm, t, arm);

        var pill = PillRect(r);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
        using (var path = Theme.Rounded(pill, R(5)))
        using (var fill = new SolidBrush(Color.FromArgb(235, Theme.Surface)))
        using (var line = new Pen(Theme.Signal, 1))
        {
            g.FillPath(fill, path);
            g.DrawPath(line, path);
        }
        Theme.DrawText(g, SizeText(r), _pillFont, pill, Theme.Text, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
        g.SmoothingMode = SmoothingMode.None;
    }

    private static string SizeText(Rectangle r) => $"{r.Width} × {r.Height}";

    private Rectangle PillRect(Rectangle r)
    {
        var sz = TextRenderer.MeasureText(SizeText(r), _pillFont);
        int w = sz.Width + R(10), h = sz.Height + R(6);
        int x = r.X, y = r.Bottom + R(8);
        if (y + h > ClientSize.Height) y = r.Bottom - h - R(8);   // flip inside when at the bottom edge
        if (x + w > ClientSize.Width) x = ClientSize.Width - w - R(4);
        return new Rectangle(Math.Max(0, x), Math.Max(0, y), w, h);
    }

    private void DrawToolbar(Graphics g)
    {
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;

        using (var path = Theme.Rounded(_bar, R(12)))
        using (var fill = new SolidBrush(Color.FromArgb(245, Theme.Surface)))
        using (var edge = new Pen(Theme.Edge, 1))
        {
            g.FillPath(fill, path);
            g.DrawPath(edge, path);
        }

        for (int i = 0; i < _btn.Length; i++)
        {
            var r = _btn[i];
            bool active = i < 3 && BtnModes[i] == _mode;
            bool hover = i == _hoverBtn;
            if (active || hover)
            {
                using var bp = Theme.Rounded(r, R(8));
                using var bb = new SolidBrush(active ? Theme.SurfaceActive : Theme.SurfaceHover);
                g.FillPath(bb, bp);
            }
            if (active)
            {
                // blue accent bar under the selected mode
                using var ab = new SolidBrush(Theme.Signal);
                using var ap = Theme.Rounded(new RectangleF(r.X + r.Width * 0.3f, r.Bottom - R(3), r.Width * 0.4f, R(3)), R(1.5f));
                g.FillPath(ab, ap);
            }
            DrawIcon(g, i == 3 ? 4 : i, r, active ? Theme.Signal : Theme.Text);
        }

        using (var sepPen = new Pen(Theme.Edge, 1))
        {
            int sx = (_btn[2].Right + _btn[3].Left) / 2;
            g.DrawLine(sepPen, sx, _bar.Y + R(12), sx, _bar.Bottom - R(12));
        }

        string hint = _hoverBtn >= 0 ? BtnNames[_hoverBtn] : _mode switch
        {
            SnipMode.Window => "Click a window",
            SnipMode.Freeform => "Draw a shape",
            _ => "Drag to select",
        };
        Theme.DrawText(g, hint, _hintFont, HintRect, _hoverBtn >= 0 ? Theme.Text : Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        g.SmoothingMode = SmoothingMode.None;
    }

    private void DrawIcon(Graphics g, int i, Rectangle box, Color c)
    {
        float u = _s;
        var cx = box.X + box.Width / 2f; var cy = box.Y + box.Height / 2f;
        using var pen = new Pen(c, 1.75f * u) { LineJoin = LineJoin.Round, StartCap = LineCap.Round, EndCap = LineCap.Round };
        using var brush = new SolidBrush(c);
        switch (i)
        {
            case 0: // rectangle: dashed marquee
                pen.DashPattern = new[] { 2.2f, 1.6f };
                g.DrawRectangle(pen, cx - 8 * u, cy - 6 * u, 16 * u, 12 * u);
                break;
            case 1: // window: frame with title bar
                g.DrawRectangle(pen, cx - 8 * u, cy - 6.5f * u, 16 * u, 13 * u);
                g.FillRectangle(brush, cx - 8 * u, cy - 6.5f * u, 16 * u, 3.5f * u);
                break;
            case 2: // full screen: monitor
                g.DrawRectangle(pen, cx - 8.5f * u, cy - 7 * u, 17 * u, 11 * u);
                g.DrawLine(pen, cx, cy + 4 * u, cx, cy + 7 * u);
                g.DrawLine(pen, cx - 4 * u, cy + 7.5f * u, cx + 4 * u, cy + 7.5f * u);
                break;
            case 3: // freeform: loose closed loop
                using (var p = new GraphicsPath())
                {
                    p.AddClosedCurve(new[]
                    {
                        new PointF(cx - 8 * u, cy - 1 * u), new PointF(cx - 3 * u, cy - 7 * u), new PointF(cx + 6 * u, cy - 5 * u),
                        new PointF(cx + 8 * u, cy + 2 * u), new PointF(cx + 1 * u, cy + 7 * u), new PointF(cx - 6 * u, cy + 5 * u),
                    }, 0.6f);
                    g.DrawPath(pen, p);
                }
                break;
            case 4: // close
                g.DrawLine(pen, cx - 5.5f * u, cy - 5.5f * u, cx + 5.5f * u, cy + 5.5f * u);
                g.DrawLine(pen, cx + 5.5f * u, cy - 5.5f * u, cx - 5.5f * u, cy + 5.5f * u);
                break;
        }
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _idle.Dispose();
        _dim.Dispose();
        _shot.Dispose();
        _hintFont.Dispose();
        _pillFont.Dispose();
        base.OnFormClosed(e);
    }
}
