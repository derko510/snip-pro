using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using static SnipPro.Native;

namespace SnipPro;

internal enum Tool { Select, Pen, Highlighter, Arrow, Box, Text, Eraser, Crop }

// ---------------------------------------------------------------- annotations (image coordinates)

internal abstract class Mark
{
    public Color Color;
    public float Width;
    public abstract void Draw(Graphics g);
    public abstract bool Hit(PointF p, float tol);
    /// <summary>Geometric extent in image coordinates (stroke width not included).</summary>
    public abstract RectangleF Bounds();
    public abstract void Offset(float dx, float dy);
    /// <summary>Independent copy, so history snapshots keep the original untouched.</summary>
    public virtual Mark Clone() => (Mark)MemberwiseClone();

    protected static float SegDist(PointF p, PointF a, PointF b)
    {
        float dx = b.X - a.X, dy = b.Y - a.Y, len = dx * dx + dy * dy;
        float t = len == 0 ? 0 : Math.Clamp(((p.X - a.X) * dx + (p.Y - a.Y) * dy) / len, 0, 1);
        float x = a.X + t * dx - p.X, y = a.Y + t * dy - p.Y;
        return MathF.Sqrt(x * x + y * y);
    }
}

internal sealed class StrokeMark : Mark
{
    public List<PointF> Points = new();
    public bool Highlighter;

    public override void Draw(Graphics g)
    {
        var c = Highlighter ? Color.FromArgb(110, Color) : Color;
        if (Points.Count == 1)
        {
            using var b = new SolidBrush(c);
            var p = Points[0];
            g.FillEllipse(b, p.X - Width / 2, p.Y - Width / 2, Width, Width);
            return;
        }
        using var pen = new Pen(c, Width)
        {
            LineJoin = LineJoin.Round,
            StartCap = Highlighter ? LineCap.Flat : LineCap.Round,
            EndCap = Highlighter ? LineCap.Flat : LineCap.Round,
        };
        using var path = new GraphicsPath();
        path.AddLines(Points.ToArray());
        g.DrawPath(pen, path); // one path, so a highlighter never darkens where it crosses itself
    }

    public override bool Hit(PointF p, float tol)
    {
        if (Points.Count == 1) return SegDist(p, Points[0], Points[0]) <= tol + Width / 2;
        for (int i = 1; i < Points.Count; i++)
            if (SegDist(p, Points[i - 1], Points[i]) <= tol + Width / 2) return true;
        return false;
    }

    public override RectangleF Bounds()
    {
        float l = float.MaxValue, t = float.MaxValue, r = float.MinValue, b = float.MinValue;
        foreach (var p in Points) { l = Math.Min(l, p.X); t = Math.Min(t, p.Y); r = Math.Max(r, p.X); b = Math.Max(b, p.Y); }
        return Points.Count == 0 ? RectangleF.Empty : RectangleF.FromLTRB(l, t, r, b);
    }

    public override void Offset(float dx, float dy)
    {
        for (int i = 0; i < Points.Count; i++) Points[i] = new PointF(Points[i].X + dx, Points[i].Y + dy);
    }

    public override Mark Clone()
    {
        var s = (StrokeMark)MemberwiseClone();
        s.Points = new List<PointF>(Points);
        return s;
    }
}

internal sealed class ArrowMark : Mark
{
    public PointF A, B;

    public override void Draw(Graphics g)
    {
        float dx = B.X - A.X, dy = B.Y - A.Y, len = MathF.Sqrt(dx * dx + dy * dy);
        if (len < 1) return;
        float ux = dx / len, uy = dy / len;
        float head = Math.Min(len, Math.Max(12, Width * 4.2f)), half = head * 0.42f;
        var baseP = new PointF(B.X - ux * head * 0.85f, B.Y - uy * head * 0.85f);
        using (var pen = new Pen(Color, Width) { StartCap = LineCap.Round, EndCap = LineCap.Flat })
            g.DrawLine(pen, A, baseP);
        var tipBase = new PointF(B.X - ux * head, B.Y - uy * head);
        using var b = new SolidBrush(Color);
        g.FillPolygon(b, new[]
        {
            B,
            new PointF(tipBase.X - uy * half, tipBase.Y + ux * half),
            new PointF(tipBase.X + uy * half, tipBase.Y - ux * half),
        });
    }

    public override bool Hit(PointF p, float tol) => SegDist(p, A, B) <= tol + Width;

    public override RectangleF Bounds() =>
        RectangleF.FromLTRB(Math.Min(A.X, B.X), Math.Min(A.Y, B.Y), Math.Max(A.X, B.X), Math.Max(A.Y, B.Y));

    public override void Offset(float dx, float dy)
    {
        A = new PointF(A.X + dx, A.Y + dy);
        B = new PointF(B.X + dx, B.Y + dy);
    }
}

internal sealed class BoxMark : Mark
{
    public RectangleF R;

    public override void Draw(Graphics g)
    {
        using var pen = new Pen(Color, Width) { LineJoin = LineJoin.Round };
        g.DrawRectangle(pen, R.X, R.Y, R.Width, R.Height);
    }

    public override bool Hit(PointF p, float tol)
    {
        var c = new[] { new PointF(R.Left, R.Top), new PointF(R.Right, R.Top), new PointF(R.Right, R.Bottom), new PointF(R.Left, R.Bottom) };
        for (int i = 0; i < 4; i++) if (SegDist(p, c[i], c[(i + 1) % 4]) <= tol + Width / 2) return true;
        return false;
    }

    public override RectangleF Bounds() => R;

    public override void Offset(float dx, float dy) => R.Offset(dx, dy);
}

internal sealed class TextMark : Mark
{
    public string Text = "";
    public PointF At;
    public float Size;

    private GraphicsPath BuildPath()
    {
        var path = new GraphicsPath();
        using var fam = new FontFamily(Theme.FontFamilyStrong);
        path.AddString(Text, fam, (int)FontStyle.Regular, Size, At, StringFormat.GenericTypographic);
        return path;
    }

    public override void Draw(Graphics g)
    {
        using var path = BuildPath();
        // A soft contrasting edge keeps text readable on any background.
        bool dark = Color.GetBrightness() < 0.35f;
        using (var edge = new Pen(dark ? Color.FromArgb(200, 255, 255, 255) : Color.FromArgb(190, 0, 0, 0), Math.Max(2f, Size / 9f)) { LineJoin = LineJoin.Round })
            g.DrawPath(edge, path);
        using var fill = new SolidBrush(Color);
        g.FillPath(fill, path);
    }

    public override bool Hit(PointF p, float tol)
    {
        var b = Bounds();
        b.Inflate(tol, tol);
        return b.Contains(p);
    }

    public override RectangleF Bounds()
    {
        using var path = BuildPath();
        var b = path.GetBounds();
        return b.Width <= 0 ? new RectangleF(At, new SizeF(Size * 0.5f, Size)) : b;
    }

    public override void Offset(float dx, float dy) => At = new PointF(At.X + dx, At.Y + dy);
}

// ---------------------------------------------------------------- editor window

/// <summary>Markup window: select, pen, highlighter, arrow, box, text, eraser, crop, zoom/pan, undo/redo, copy, save.</summary>
internal sealed class EditorForm : Form
{
    private sealed record Snapshot(List<Mark> Marks, Rectangle Crop);
    private sealed record Btn(string Id, string Label, string Key);

    private readonly Bitmap _base;
    private string? _path;
    private List<Mark> _marks = new();
    private Rectangle _crop;
    private readonly Stack<Snapshot> _undo = new(), _redo = new();
    private bool _dirty;

    private Tool _tool = Tool.Pen;
    private Color _color;
    private int _size = 1; // 0 small, 1 medium, 2 large

    private static readonly Color[] Swatches =
    {
        Color.FromArgb(0x2E, 0x8B, 0xFF), // accent blue
        Color.FromArgb(0xFF, 0x3B, 0x30), // red
        Color.FromArgb(0xFF, 0xD6, 0x0A), // yellow
        Color.FromArgb(0x30, 0xD1, 0x58), // green
        Color.White,
        Color.Black,
    };

    private static readonly float[] PenWidths = { 3f, 6f, 10f };
    private static readonly float[] HighlightWidths = { 14f, 24f, 38f };
    private static readonly float[] TextSizes = { 20f, 30f, 46f };
    private static readonly float[] ZoomSteps = { 0.1f, 0.125f, 0.25f, 0.333f, 0.5f, 0.667f, 0.75f, 1f, 1.25f, 1.5f, 2f, 3f, 4f, 5f, 6f, 8f };
    private const float MaxZoom = 8f;

    private static readonly (Tool tool, string id, string label, string key)[] Tools =
    {
        (Tool.Select, "select", "Select", "V"),
        (Tool.Pen, "pen", "Pen", "P"),
        (Tool.Highlighter, "hl", "Highlighter", "H"),
        (Tool.Arrow, "arrow", "Arrow", "A"),
        (Tool.Box, "box", "Rectangle", "R"),
        (Tool.Text, "text", "Text", "T"),
        (Tool.Eraser, "eraser", "Eraser", "E"),
        (Tool.Crop, "crop", "Crop", "C"),
    };

    // layout
    private float _s = 1f;
    private readonly List<(Btn b, Rectangle r)> _buttons = new();
    private Rectangle _toolbar, _status, _canvas, _view; // _view: whole (cropped) image on screen; may overhang the canvas
    private float _zoom = 1f;
    private bool _fit = true;
    private Point _origin;
    private Bitmap? _cache; // composite: view-sized when zoom < 1, full resolution otherwise
    private Bitmap? _baseLayer; // the image alone at the cache's scale
    private bool _draft, _baseIsDraft; // quick nearest-neighbour resample while zooming, refined once the zoom settles
    private readonly System.Windows.Forms.Timer _refineTimer = new() { Interval = 180 };
    private string? _hover;
    private string _flash = "";
    private readonly System.Windows.Forms.Timer _flashTimer = new() { Interval = 1800 };
    private Font _ui = null!, _uiStrong = null!;

    // interaction
    private Mark? _live;
    private bool _drawing, _erasedThisDrag;
    private PointF _down;
    private RectangleF _cropDrag;
    private TextBox? _textBox;
    private PointF _textAt;
    private TextMark? _textEditing;
    private float _textSize;
    private Color _textColor;
    private bool _caretOn;
    private readonly System.Windows.Forms.Timer _caretTimer = new() { Interval = 530 };

    // selection
    private Mark? _sel;          // selected mark (a member of _marks)
    private Mark? _lifted;       // mark left out of the cache while it is being changed
    private Mark? _editOrig, _editCopy;
    private int _handle = -1;    // -1 = move
    private bool _selDragging;
    private Point _downScreen;

    // panning
    private bool _spaceDown, _panning;
    private Point _panStart, _panOrigin;

    public EditorForm(Bitmap image, string? path)
    {
        _base = new Bitmap(image.Width, image.Height, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(_base)) { g.CompositingMode = CompositingMode.SourceCopy; g.DrawImageUnscaled(image, 0, 0); }
        _path = path;
        _crop = new Rectangle(Point.Empty, _base.Size);
        _color = Swatches[1];

        Text = path != null ? $"Snip Pro markup  {Path.GetFileName(path)}" : "Snip Pro markup";
        Icon = Theme.MakeIcon(32);
        BackColor = Color.FromArgb(0x0C, 0x0C, 0x0D);
        AutoScaleMode = AutoScaleMode.None;
        KeyPreview = true;
        StartPosition = FormStartPosition.Manual;
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);

        _flashTimer.Tick += (_, _) => { _flash = ""; _flashTimer.Stop(); Invalidate(_status); };
        _caretTimer.Tick += (_, _) => { _caretOn = !_caretOn; if (_textBox != null) Invalidate(_canvas); };
        _refineTimer.Tick += (_, _) =>
        {
            _refineTimer.Stop();
            if (_baseIsDraft) { InvalidateBase(); Invalidate(_canvas); }
        };
    }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        try
        {
            int on = 1; DwmSetWindowAttribute(Handle, 20, ref on, 4);              // dark title bar
            int black = 0x000D0C0C; DwmSetWindowAttribute(Handle, 35, ref black, 4); // caption colour
            int edge = 0x002D2A2A; DwmSetWindowAttribute(Handle, 34, ref edge, 4);   // border colour
        }
        catch { }
        UpdateScale();

        // Size the window to the snip, within 85% of the screen.
        var area = Screen.FromPoint(Cursor.Position).WorkingArea;
        int chromeH = R(56) + R(28) + R(48) + (Height - ClientSize.Height);
        int minW = R(880), minH = R(520);
        int w = Math.Min(Math.Max(_base.Width + R(64), minW), Math.Max(minW, (int)(area.Width * 0.85)));
        int h = Math.Min(Math.Max(_base.Height + chromeH, minH), Math.Max(minH, (int)(area.Height * 0.85)));
        MinimumSize = new Size(R(860), R(420));
        Bounds = new Rectangle(area.X + (area.Width - w) / 2, area.Y + (area.Height - h) / 2, w, h);
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        Activate();
        SetForegroundWindow(Handle);
    }

    protected override void OnDpiChanged(DpiChangedEventArgs e)
    {
        base.OnDpiChanged(e);
        UpdateScale();
        Relayout();
        Invalidate();
    }

    private void UpdateScale()
    {
        _s = DeviceDpi / 96f;
        _ui?.Dispose(); _uiStrong?.Dispose();
        _ui = new Font(Theme.FontFamily, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _uiStrong = new Font(Theme.FontFamilyStrong, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
    }

    private int R(float v) => (int)Math.Round(v * _s);

    // ---------------------------------------------------------------- layout

    protected override void OnResize(EventArgs e)
    {
        base.OnResize(e);
        Relayout();
    }

    private void Relayout()
    {
        if (_ui == null) return;
        var c = ClientRectangle;
        _toolbar = new Rectangle(0, 0, c.Width, R(56));
        _status = new Rectangle(0, c.Height - R(28), c.Width, R(28));
        _canvas = Rectangle.FromLTRB(0, _toolbar.Bottom, c.Width, _status.Top);
        _buttons.Clear();

        // Tool groups: [select] | [pen .. eraser] | [crop]. Each group gap is 16px; separators sit in its middle.
        int b = R(38), gap = R(2), y = (_toolbar.Height - b) / 2, x = R(12);
        foreach (var t in Tools)
        {
            if (t.tool is Tool.Pen or Tool.Crop) x += R(14);
            _buttons.Add((new Btn(t.id, t.label, t.key), new Rectangle(x, y, b, b)));
            x += b + gap;
        }

        x += R(18);
        int sw = R(22), sy = (_toolbar.Height - sw) / 2;
        for (int i = 0; i < Swatches.Length; i++)
        {
            _buttons.Add((new Btn("color" + i, ColorName(i), (i + 1).ToString()), new Rectangle(x, sy, sw, sw)));
            x += sw + R(8);
        }

        x += R(12);
        string[] sizes = { "Thin", "Medium", "Thick" };
        for (int i = 0; i < 3; i++)
        {
            _buttons.Add((new Btn("size" + i, sizes[i] + " stroke", ""), new Rectangle(x, y, R(30), b)));
            x += R(30);
        }

        // right side actions
        int rx = c.Width - R(12);
        var actions = new[] { ("save", "Save", "Ctrl+S"), ("copy", "Copy", "Ctrl+C"), ("", "", ""), ("redo", "Redo", "Ctrl+Y"), ("undo", "Undo", "Ctrl+Z") };
        foreach (var (id, label, key) in actions)
        {
            if (id == "") { rx -= R(12); continue; }
            rx -= b;
            _buttons.Add((new Btn(id, label, key), new Rectangle(rx, y, b, b)));
            rx -= gap;
        }

        LayoutView();
    }

    private static string ColorName(int i) => i switch { 0 => "Blue", 1 => "Red", 2 => "Yellow", 3 => "Green", 4 => "White", _ => "Black" };

    // ---------------------------------------------------------------- view: zoom and pan

    private float FitZoom()
    {
        var avail = Rectangle.Inflate(_canvas, -R(24), -R(24));
        float z = Math.Min(1f, Math.Min((float)avail.Width / _crop.Width, (float)avail.Height / _crop.Height));
        return z <= 0 ? 0.01f : z;
    }

    private Size ViewSize(float z) => new(Math.Max(1, (int)Math.Round(_crop.Width * z)), Math.Max(1, (int)Math.Round(_crop.Height * z)));

    private void SetZoomValue(float z)
    {
        // The view-sized cache only depends on zoom below 100%; at and above it the full-resolution cache is reused.
        if (Math.Abs(z - _zoom) > 1e-6f && (z < 1 || _zoom < 1)) InvalidateBase();
        _zoom = z;
    }

    /// <summary>Recomputes the view after a resize, crop or fit request.</summary>
    private void LayoutView()
    {
        if (_canvas.Width <= 0 || _canvas.Height <= 0) return;
        if (_fit) SetZoomValue(FitZoom());
        _view = new Rectangle(_origin, ViewSize(_zoom));
        ClampOrigin();
        PositionTextBox();
        Invalidate();
    }

    /// <summary>Centres an image that fits; otherwise keeps it from leaving the canvas (24px slack at the edges).</summary>
    private void ClampOrigin()
    {
        int m = R(24), x = _view.X, y = _view.Y;
        x = _view.Width <= _canvas.Width - 2 * m
            ? _canvas.X + (_canvas.Width - _view.Width) / 2
            : Math.Clamp(x, _canvas.Right - m - _view.Width, _canvas.Left + m);
        y = _view.Height <= _canvas.Height - 2 * m
            ? _canvas.Y + (_canvas.Height - _view.Height) / 2
            : Math.Clamp(y, _canvas.Bottom - m - _view.Height, _canvas.Top + m);
        _origin = new Point(x, y);
        _view.Location = _origin;
    }

    private Point CanvasCentre => new(_canvas.X + _canvas.Width / 2, _canvas.Y + _canvas.Height / 2);

    private void ZoomAt(float z, Point anchor)
    {
        z = Math.Clamp(z, Math.Min(0.1f, FitZoom()), MaxZoom);
        var ip = ToImage(anchor);
        _fit = false;
        if (z < 1) _draft = true;
        SetZoomValue(z);
        var size = ViewSize(z);
        _view = new Rectangle((int)Math.Round(anchor.X - (ip.X - _crop.X) * z), (int)Math.Round(anchor.Y - (ip.Y - _crop.Y) * z), size.Width, size.Height);
        ClampOrigin();
        PositionTextBox();
        Invalidate();
    }

    private void ZoomStep(int dir)
    {
        float z = _zoom;
        float next = dir > 0
            ? ZoomSteps.FirstOrDefault(s => s > z * 1.01f, MaxZoom)
            : ZoomSteps.LastOrDefault(s => s < z * 0.99f, Math.Min(0.1f, FitZoom()));
        ZoomAt(next, CanvasCentre);
    }

    private void FitToWindow()
    {
        _fit = true;
        LayoutView();
    }

    private void ToggleZoom()
    {
        if (_fit || Math.Abs(_zoom - 1f) > 1e-4f) ZoomAt(1f, CanvasCentre);
        else FitToWindow();
    }

    private void ScrollBy(int dx, int dy)
    {
        _view.Offset(dx, dy);
        ClampOrigin();
        PositionTextBox();
        Invalidate(_canvas);
    }

    // ---------------------------------------------------------------- rendering

    private void ApplyImageTransform(Graphics g, Point origin)
    {
        g.TranslateTransform(origin.X, origin.Y);
        g.ScaleTransform(_zoom, _zoom);
        g.TranslateTransform(-_crop.X, -_crop.Y);
    }

    /// <summary>Marks changed: rebuild the composite (cheap: a blit plus the marks).</summary>
    private void InvalidateCache()
    {
        _cache?.Dispose();
        _cache = null;
    }

    /// <summary>Zoom or crop changed: the image itself must be resampled too.</summary>
    private void InvalidateBase()
    {
        _baseLayer?.Dispose();
        _baseLayer = null;
        InvalidateCache();
    }

    /// <summary>The cropped image at view scale (below 100%) or full resolution. Resampled only on zoom/crop change.</summary>
    private Bitmap BaseLayer()
    {
        if (_baseLayer != null) return _baseLayer;
        bool scaled = _zoom < 1;
        var size = scaled ? ViewSize(_zoom) : _crop.Size;
        _baseLayer = new Bitmap(size.Width, size.Height, PixelFormat.Format32bppPArgb);
        using var g = Graphics.FromImage(_baseLayer);
        g.CompositingMode = CompositingMode.SourceCopy;
        _baseIsDraft = scaled && _draft;
        _draft = false;
        g.InterpolationMode = !scaled ? InterpolationMode.NearestNeighbor : _baseIsDraft ? InterpolationMode.NearestNeighbor : InterpolationMode.HighQualityBicubic;
        g.PixelOffsetMode = PixelOffsetMode.Half;
        g.DrawImage(_base, new Rectangle(Point.Empty, size), _crop, GraphicsUnit.Pixel);
        if (_baseIsDraft) { _refineTimer.Stop(); _refineTimer.Start(); }
        return _baseLayer;
    }

    /// <summary>Image plus committed marks. Built once per change; panning only blits the visible part of it.</summary>
    private Bitmap Cache()
    {
        if (_cache != null) return _cache;
        var layer = BaseLayer();
        float z = _zoom < 1 ? _zoom : 1f;
        _cache = new Bitmap(layer.Width, layer.Height, PixelFormat.Format32bppPArgb);
        using var g = Graphics.FromImage(_cache);
        g.CompositingMode = CompositingMode.SourceCopy;
        g.DrawImageUnscaled(layer, 0, 0);
        g.CompositingMode = CompositingMode.SourceOver;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.ScaleTransform(z, z);
        g.TranslateTransform(-_crop.X, -_crop.Y);
        foreach (var m in _marks) if (!ReferenceEquals(m, _lifted)) m.Draw(g);
        return _cache;
    }

    /// <summary>The finished image: cropped, with every mark burned in.</summary>
    public Bitmap Render()
    {
        var bmp = new Bitmap(_crop.Width, _crop.Height, PixelFormat.Format32bppArgb);
        using var g = Graphics.FromImage(bmp);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TranslateTransform(-_crop.X, -_crop.Y);
        g.DrawImage(_base, _crop, _crop, GraphicsUnit.Pixel);
        foreach (var m in _marks) m.Draw(g);
        return bmp;
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.Clear(BackColor);

        if (_view.Width > 0)
        {
            var state = g.Save();
            g.SetClip(_canvas);

            // Blit only the visible slice of the cache: 1:1 below 100%, nearest-neighbour above.
            var vis = Rectangle.Intersect(Rectangle.Intersect(_view, _canvas), e.ClipRectangle);
            if (vis.Width > 0 && vis.Height > 0)
            {
                var bmp = Cache();
                float cs = _zoom < 1 ? 1f : _zoom;
                int x0 = Math.Clamp((int)Math.Floor((vis.Left - _view.X) / cs), 0, bmp.Width);
                int x1 = Math.Clamp((int)Math.Ceiling((vis.Right - _view.X) / cs), 0, bmp.Width);
                int y0 = Math.Clamp((int)Math.Floor((vis.Top - _view.Y) / cs), 0, bmp.Height);
                int y1 = Math.Clamp((int)Math.Ceiling((vis.Bottom - _view.Y) / cs), 0, bmp.Height);
                if (x1 > x0 && y1 > y0)
                {
                    g.InterpolationMode = InterpolationMode.NearestNeighbor;
                    g.PixelOffsetMode = PixelOffsetMode.Half;
                    g.DrawImage(bmp, new RectangleF(_view.X + x0 * cs, _view.Y + y0 * cs, (x1 - x0) * cs, (y1 - y0) * cs),
                        new RectangleF(x0, y0, x1 - x0, y1 - y0), GraphicsUnit.Pixel);
                    g.PixelOffsetMode = PixelOffsetMode.Default;
                }
            }
            using (var frame = new Pen(Theme.Edge, 1)) g.DrawRectangle(frame, _view.X - 1, _view.Y - 1, _view.Width + 1, _view.Height + 1);

            var inner = g.Save();
            g.IntersectClip(_view);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            ApplyImageTransform(g, _view.Location);
            _editCopy?.Draw(g);
            _live?.Draw(g);
            g.Restore(inner);

            if (_tool == Tool.Select && _textEditing == null && (_editCopy ?? _sel) is { } selected)
                DrawSelection(g, selected);

            if (_textBox != null) DrawTextEditing(g);

            if (_tool == Tool.Crop && _drawing && _cropDrag.Width > 0)
            {
                var r = ToScreen(_cropDrag);
                using var dim = new SolidBrush(Color.FromArgb(150, 0, 0, 0));
                using var reg = new Region(_view); reg.Exclude(r);
                g.FillRegion(dim, reg);
                using var edge = new Pen(Theme.Signal, Math.Max(1, R(1.5f)));
                g.DrawRectangle(edge, r.X, r.Y, r.Width, r.Height);
            }
            g.Restore(state);
        }

        DrawToolbar(g);
        DrawStatus(g);
    }

    private void DrawSelection(Graphics g, Mark m)
    {
        var r = SelRect(m);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        // A faint dark halo under the dashes keeps the outline visible on light and blue backgrounds alike.
        using (var halo = new Pen(Color.FromArgb(60, 0, 0, 0), Math.Max(3f, 3f * _s)))
            g.DrawRectangle(halo, r.X, r.Y, r.Width, r.Height);
        using (var dash = new Pen(Theme.Signal, Math.Max(1f, 1.25f * _s)) { DashPattern = new[] { 4f, 3f } })
            g.DrawRectangle(dash, r.X, r.Y, r.Width, r.Height);

        float hs = R(9);
        using var fill = new SolidBrush(Theme.Text);
        using var rim = new Pen(Theme.Signal, Math.Max(1.5f, 1.6f * _s));
        foreach (var (id, pt) in HandlesFor(m))
        {
            var hr = new RectangleF(pt.X - hs / 2, pt.Y - hs / 2, hs, hs);
            if (id >= 100)
            {
                g.FillEllipse(fill, hr);
                g.DrawEllipse(rim, hr);
            }
            else
            {
                using var hp = Theme.Rounded(hr, R(2));
                g.FillPath(fill, hp);
                g.DrawPath(rim, hp);
            }
        }
        g.SmoothingMode = SmoothingMode.None;
    }

    private void DrawToolbar(Graphics g)
    {
        using (var bg = new SolidBrush(Theme.Surface)) g.FillRectangle(bg, _toolbar);
        using (var line = new Pen(Theme.Edge, 1)) g.DrawLine(line, 0, _toolbar.Bottom - 1, _toolbar.Width, _toolbar.Bottom - 1);
        g.SmoothingMode = SmoothingMode.AntiAlias;

        foreach (var (b, r) in _buttons)
        {
            bool hover = _hover == b.Id;
            if (b.Id.StartsWith("color"))
            {
                int i = b.Id[5] - '0';
                bool sel = Swatches[i].ToArgb() == _color.ToArgb();
                var rf = new RectangleF(r.X, r.Y, r.Width, r.Height);
                if (sel || hover)
                {
                    using var ring = new Pen(sel ? Theme.Text : Theme.TextDim, Math.Max(1.5f, 1.5f * _s));
                    g.DrawEllipse(ring, RectangleF.Inflate(rf, R(3), R(3)));
                }
                using var fill = new SolidBrush(Swatches[i]);
                g.FillEllipse(fill, rf);
                if (Swatches[i].ToArgb() == Color.Black.ToArgb())
                {
                    using var e = new Pen(Theme.Edge, 1);
                    g.DrawEllipse(e, rf);
                }
                continue;
            }

            if (b.Id.StartsWith("size"))
            {
                int i = b.Id[4] - '0';
                bool sel = i == _size;
                if (hover || sel)
                {
                    using var bp = Theme.Rounded(r, R(7));
                    using var bb = new SolidBrush(sel ? Theme.SurfaceActive : Theme.SurfaceHover);
                    g.FillPath(bb, bp);
                }
                float d = (new[] { 4f, 7f, 11f })[i] * _s;
                using var dot = new SolidBrush(sel ? Theme.Signal : Theme.Text);
                g.FillEllipse(dot, r.X + (r.Width - d) / 2, r.Y + (r.Height - d) / 2, d, d);
                continue;
            }

            bool active = Tools.Any(t => t.id == b.Id && t.tool == _tool);
            bool disabled = (b.Id == "undo" && _undo.Count == 0) || (b.Id == "redo" && _redo.Count == 0);
            if ((hover && !disabled) || active)
            {
                using var bp = Theme.Rounded(r, R(8));
                using var bb = new SolidBrush(active ? Theme.SurfaceActive : Theme.SurfaceHover);
                g.FillPath(bb, bp);
            }
            if (active)
            {
                using var ab = new SolidBrush(Theme.Signal);
                using var ap = Theme.Rounded(new RectangleF(r.X + r.Width * 0.3f, r.Bottom - R(3), r.Width * 0.4f, R(3)), R(1.5f));
                g.FillPath(ab, ap);
            }
            var ink = disabled ? Color.FromArgb(0x4A, 0x4A, 0x4E) : active ? Theme.Signal : Theme.Text;
            Icons.Draw(g, b.Id, r, ink, _s, b.Id == "pen" || b.Id == "hl" ? _color : (Color?)null);
        }

        // Group separators, each centred in the gap between two groups.
        using var sep = new Pen(Theme.Edge, 1);
        Rectangle Btn(string id) => _buttons.First(x => x.b.Id == id).r;
        var select = Btn("select"); var pen = Btn("pen");
        var eraser = Btn("eraser"); var crop = Btn("crop");
        var lastColor = Btn("color" + (Swatches.Length - 1)); var firstColor = Btn("color0");
        var firstSize = Btn("size0");
        var redo = Btn("redo"); var copy = Btn("copy");
        int top = _toolbar.Y + R(16), bot = _toolbar.Bottom - R(16);
        foreach (var sx in new[]
        {
            (select.Right + pen.X) / 2,
            (eraser.Right + crop.X) / 2,
            (crop.Right + firstColor.X) / 2,
            (lastColor.Right + firstSize.X) / 2,
            (redo.Right + copy.X) / 2,
        })
            g.DrawLine(sep, sx, top, sx, bot);
        g.SmoothingMode = SmoothingMode.None;
    }

    private string ZoomText => _fit ? $"Fit  {Math.Round(_zoom * 100)}%" : $"{Math.Round(_zoom * 100)}%";

    private Rectangle ZoomChipRect()
    {
        var sz = TextRenderer.MeasureText(ZoomText, _ui, Size.Empty, TextFormatFlags.NoPadding | TextFormatFlags.SingleLine);
        int w = sz.Width + R(16);
        return new Rectangle(_status.Right - R(6) - w, _status.Y + R(4), w, _status.Height - R(7));
    }

    private void DrawStatus(Graphics g)
    {
        using (var bg = new SolidBrush(Theme.Surface)) g.FillRectangle(bg, _status);
        using (var line = new Pen(Theme.Edge, 1)) g.DrawLine(line, 0, _status.Y, _status.Width, _status.Y);

        string left;
        Color leftColor = Theme.TextDim;
        if (_flash != "") { left = _flash; leftColor = Theme.Signal; }
        else if (_hover == "zoom")
        {
            left = _fit || Math.Abs(_zoom - 1f) > 1e-4f ? "Zoom to 100%   Ctrl+1" : "Fit to window   Ctrl+0";
            leftColor = Theme.Text;
        }
        else if (_hover != null && _buttons.FirstOrDefault(x => x.b.Id == _hover).b is { } hb)
        {
            left = hb.Key != "" ? $"{hb.Label}   {hb.Key}" : hb.Label;
            leftColor = Theme.Text;
        }
        else if (_spaceDown || _panning) left = "Drag to pan";
        else left = _tool switch
        {
            Tool.Select => _sel != null
                ? "Drag to move. Pull a handle to resize. Pick a colour or size to restyle. Delete removes it"
                : "Click a mark to select it. Double-click text to edit it",
            Tool.Pen => "Draw freehand",
            Tool.Highlighter => "Drag over what matters",
            Tool.Arrow => "Drag to point at something",
            Tool.Box => "Drag to outline an area",
            Tool.Text => "Click where the text goes, or click existing text to edit it. Enter to place it",
            Tool.Eraser => "Click or drag over a mark to remove it",
            Tool.Crop => "Drag the area to keep",
            _ => "",
        };

        var pad = R(12);
        var chip = ZoomChipRect();
        Theme.DrawText(g, left, _ui, Rectangle.FromLTRB(pad, _status.Y, chip.X - R(150), _status.Bottom), leftColor, TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);

        Theme.DrawText(g, $"{_crop.Width} × {_crop.Height}", _ui, Rectangle.FromLTRB(chip.X - R(150), _status.Y, chip.X - R(4), _status.Bottom), Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.Right);

        bool hover = _hover == "zoom";
        if (hover)
        {
            var sm = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using var cp = Theme.Rounded(chip, R(5));
            using var cb = new SolidBrush(Theme.SurfaceActive);
            g.FillPath(cb, cp);
            g.SmoothingMode = sm;
        }
        Theme.DrawText(g, ZoomText, _ui, chip, hover ? Theme.Text : Theme.TextDim, TextFormatFlags.VerticalCenter | TextFormatFlags.HorizontalCenter);
    }

    // ---------------------------------------------------------------- coordinates

    private PointF ToImage(Point p) => new((p.X - _view.X) / _zoom + _crop.X, (p.Y - _view.Y) / _zoom + _crop.Y);

    private PointF ToScreenF(PointF p) => new(_view.X + (p.X - _crop.X) * _zoom, _view.Y + (p.Y - _crop.Y) * _zoom);

    private RectangleF ToScreenF(RectangleF r) => new(
        _view.X + (r.X - _crop.X) * _zoom, _view.Y + (r.Y - _crop.Y) * _zoom, r.Width * _zoom, r.Height * _zoom);

    private Rectangle ToScreen(RectangleF r) => Rectangle.Round(ToScreenF(r));

    private float StrokeWidth => _tool == Tool.Highlighter ? HighlightWidths[_size] : PenWidths[_size];
    private float TextSize => TextSizes[_size];

    // ---------------------------------------------------------------- selection geometry

    /// <summary>Screen rectangle of the selection outline.</summary>
    private RectangleF SelRect(Mark m)
    {
        var b = m.Bounds();
        if (m is not TextMark) b.Inflate(m.Width / 2, m.Width / 2);
        var r = ToScreenF(b);
        r.Inflate(R(5), R(5));
        return r;
    }

    /// <summary>Handles in screen coordinates. 0..7 run clockwise from top-left; 100/101 are arrow ends.</summary>
    private List<(int id, PointF pt)> HandlesFor(Mark m)
    {
        var list = new List<(int, PointF)>();
        if (m is ArrowMark a)
        {
            list.Add((100, ToScreenF(a.A)));
            list.Add((101, ToScreenF(a.B)));
            return list;
        }
        var r = SelRect(m);
        float cx = r.X + r.Width / 2, cy = r.Y + r.Height / 2;
        var pos = new[]
        {
            new PointF(r.Left, r.Top), new PointF(cx, r.Top), new PointF(r.Right, r.Top), new PointF(r.Right, cy),
            new PointF(r.Right, r.Bottom), new PointF(cx, r.Bottom), new PointF(r.Left, r.Bottom), new PointF(r.Left, cy),
        };
        int[] ids = m switch
        {
            BoxMark => new[] { 0, 1, 2, 3, 4, 5, 6, 7 },
            StrokeMark s when s.Points.Count > 1 => new[] { 0, 2, 4, 6 },
            TextMark => new[] { 4 },
            _ => Array.Empty<int>(),
        };
        foreach (var id in ids) list.Add((id, pos[id]));
        return list;
    }

    private int HitHandle(Point p)
    {
        if (_sel == null) return -1;
        float tol = R(7);
        foreach (var (id, pt) in HandlesFor(_sel))
            if (Math.Abs(pt.X - p.X) <= tol && Math.Abs(pt.Y - p.Y) <= tol) return id;
        return -1;
    }

    private Mark? TopHit(PointF p, Func<Mark, bool>? filter = null)
    {
        float tol = 6f / _zoom;
        for (int i = _marks.Count - 1; i >= 0; i--)
            if ((filter == null || filter(_marks[i])) && _marks[i].Hit(p, tol)) return _marks[i];
        return null;
    }

    private static Cursor HandleCursor(int id) => id switch
    {
        0 or 4 => Cursors.SizeNWSE,
        2 or 6 => Cursors.SizeNESW,
        1 or 5 => Cursors.SizeNS,
        3 or 7 => Cursors.SizeWE,
        _ => Cursors.SizeAll,
    };

    /// <summary>Rebuilds the edited copy from the original for the current pointer position.</summary>
    private void ApplyEdit(PointF p)
    {
        if (_editOrig == null) return;
        float dx = p.X - _down.X, dy = p.Y - _down.Y;
        var m = _editOrig.Clone();
        if (_handle < 0) m.Offset(dx, dy);
        else switch (m)
        {
            case BoxMark b:
            {
                var r0 = ((BoxMark)_editOrig).R;
                float l = r0.Left, t = r0.Top, r = r0.Right, bt = r0.Bottom;
                if (_handle is 0 or 6 or 7) l += dx;
                if (_handle is 2 or 3 or 4) r += dx;
                if (_handle is 0 or 1 or 2) t += dy;
                if (_handle is 4 or 5 or 6) bt += dy;
                b.R = RectangleF.FromLTRB(Math.Min(l, r), Math.Min(t, bt), Math.Max(l, r), Math.Max(t, bt));
                break;
            }
            case ArrowMark a:
                if (_handle == 100) a.A = new PointF(a.A.X + dx, a.A.Y + dy);
                else a.B = new PointF(a.B.X + dx, a.B.Y + dy);
                break;
            case TextMark t:
            {
                // Scale font size by how far the bottom-right corner moved along the box diagonal.
                var b0 = _editOrig.Bounds();
                float vx = Math.Max(1, b0.Width), vy = Math.Max(1, b0.Height);
                float s = ((vx + dx) * vx + (vy + dy) * vy) / (vx * vx + vy * vy);
                t.Size = Math.Clamp(((TextMark)_editOrig).Size * s, 6f, 1000f);
                break;
            }
            case StrokeMark st:
            {
                var b0 = _editOrig.Bounds();
                var corners = new[] { new PointF(b0.Left, b0.Top), PointF.Empty, new PointF(b0.Right, b0.Top), PointF.Empty, new PointF(b0.Right, b0.Bottom), PointF.Empty, new PointF(b0.Left, b0.Bottom) };
                var moving = corners[_handle];
                var fixedPt = corners[(_handle + 4) % 8];
                float ox = moving.X - fixedPt.X, oy = moving.Y - fixedPt.Y;
                float sx = Math.Abs(ox) < 0.5f ? 1 : (ox + dx) / ox;
                float sy = Math.Abs(oy) < 0.5f ? 1 : (oy + dy) / oy;
                if ((ModifierKeys & Keys.Shift) != 0) sx = sy = Math.Abs(sx) >= Math.Abs(sy) ? sx : sy;
                static float Floor(float v) => Math.Abs(v) < 0.02f ? (v < 0 ? -0.02f : 0.02f) : v;
                sx = Floor(sx); sy = Floor(sy);
                for (int i = 0; i < st.Points.Count; i++)
                {
                    var q = st.Points[i];
                    st.Points[i] = new PointF(fixedPt.X + (q.X - fixedPt.X) * sx, fixedPt.Y + (q.Y - fixedPt.Y) * sy);
                }
                break;
            }
        }
        _editCopy = m;
    }

    private void SelectMark(Mark? m)
    {
        _sel = m;
        if (m != null)
        {
            // The toolbar mirrors the selected mark, so the swatch/size you see is what it has.
            _color = m.Color;
            float[] table = m switch { TextMark => TextSizes, StrokeMark { Highlighter: true } => HighlightWidths, _ => PenWidths };
            float v = m is TextMark t ? t.Size : m.Width;
            int idx = Array.FindIndex(table, x => Math.Abs(x - v) < 0.01f);
            if (idx >= 0) _size = idx;
        }
        Invalidate();
    }

    /// <summary>Replaces the selected mark with a changed copy, as one undo step.</summary>
    private void ChangeSelected(Action<Mark> change)
    {
        if (_sel == null) return;
        int i = _marks.IndexOf(_sel);
        if (i < 0) { _sel = null; return; }
        var c = _sel.Clone();
        change(c);
        Checkpoint();
        _marks[i] = c;
        _sel = c;
        InvalidateCache();
        Invalidate();
    }

    private void RecolorSelected(Color c)
    {
        if (_tool != Tool.Select || _sel == null || _sel.Color.ToArgb() == c.ToArgb()) return;
        ChangeSelected(m => m.Color = c);
    }

    private void ResizeSelected(int size)
    {
        if (_tool != Tool.Select || _sel == null) return;
        if (_sel is TextMark t)
        {
            if (Math.Abs(t.Size - TextSizes[size]) < 0.01f) return;
            ChangeSelected(m => ((TextMark)m).Size = TextSizes[size]);
            return;
        }
        float w = _sel is StrokeMark { Highlighter: true } ? HighlightWidths[size] : PenWidths[size];
        if (Math.Abs(_sel.Width - w) < 0.01f) return;
        ChangeSelected(m => m.Width = w);
    }

    private void DeleteSelected()
    {
        if (_sel == null) return;
        int i = _marks.IndexOf(_sel);
        _sel = null;
        if (i < 0) return;
        Checkpoint();
        _marks.RemoveAt(i);
        InvalidateCache();
        Invalidate();
        Flash("Deleted. Ctrl+Z to undo");
    }

    private void CancelSelectionDrag()
    {
        _selDragging = false;
        _editOrig = _editCopy = null;
        if (_lifted != null && _textEditing == null) { _lifted = null; InvalidateCache(); }
        Invalidate();
    }

    // ---------------------------------------------------------------- history

    private void Checkpoint()
    {
        _undo.Push(new Snapshot(new List<Mark>(_marks), _crop));
        _redo.Clear();
        _dirty = true;
    }

    private void Undo()
    {
        CommitText();
        if (_undo.Count == 0) return;
        _redo.Push(new Snapshot(new List<Mark>(_marks), _crop));
        var s = _undo.Pop();
        Restore(s);
    }

    private void Redo()
    {
        CommitText();
        if (_redo.Count == 0) return;
        _undo.Push(new Snapshot(new List<Mark>(_marks), _crop));
        Restore(_redo.Pop());
    }

    private void Restore(Snapshot s)
    {
        if (_selDragging) CancelSelectionDrag();
        bool cropChanged = s.Crop != _crop;
        _marks = new List<Mark>(s.Marks);
        _crop = s.Crop;
        _dirty = true;
        if (_sel != null && !_marks.Contains(_sel)) _sel = null;
        if (cropChanged) { InvalidateBase(); _fit = true; LayoutView(); } else { InvalidateCache(); Invalidate(); }
    }

    private void Commit(Mark m)
    {
        Checkpoint();
        _marks.Add(m);
        InvalidateCache();
        Invalidate();
    }

    // ---------------------------------------------------------------- mouse

    private void UpdateCursor(Point p)
    {
        string? hover = _buttons.FirstOrDefault(x => x.r.Contains(p)).b?.Id;
        if (_panning || (_spaceDown && _canvas.Contains(p))) { Cursor = Cursors.Hand; return; }
        if (hover != null || ZoomChipRect().Contains(p)) { Cursor = Cursors.Hand; return; }
        if (_selDragging) { Cursor = _handle < 0 ? Cursors.SizeAll : HandleCursor(_handle); return; }
        if (!_canvas.Contains(p)) { Cursor = Cursors.Default; return; }

        if (_tool == Tool.Select)
        {
            int h = HitHandle(p);
            if (h >= 0) { Cursor = HandleCursor(h); return; }
            var ip = ToImage(p);
            Cursor = TopHit(ip) != null || (_sel != null && SelRect(_sel).Contains(p)) ? Cursors.SizeAll : Cursors.Default;
            return;
        }
        if (_tool == Tool.Text && _textBox == null && TopHit(ToImage(p), m => m is TextMark) != null) { Cursor = Cursors.IBeam; return; }
        Cursor = _view.Contains(p) ? (_tool == Tool.Text ? Cursors.IBeam : Cursors.Cross) : Cursors.Default;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        string? hover = _buttons.FirstOrDefault(x => x.r.Contains(e.Location)).b?.Id;
        if (hover == null && ZoomChipRect().Contains(e.Location)) hover = "zoom";
        if (hover != _hover) { _hover = hover; Invalidate(_toolbar); Invalidate(_status); }
        UpdateCursor(e.Location);

        if (_panning)
        {
            _view.Location = new Point(_panOrigin.X + e.X - _panStart.X, _panOrigin.Y + e.Y - _panStart.Y);
            ClampOrigin();
            PositionTextBox();
            Invalidate(_canvas);
            return;
        }

        if (_selDragging)
        {
            if (_editCopy == null && Math.Abs(e.X - _downScreen.X) + Math.Abs(e.Y - _downScreen.Y) < R(3)) return;
            if (_lifted == null) { _lifted = _editOrig; InvalidateCache(); }
            ApplyEdit(ToImage(e.Location));
            Invalidate(_canvas);
            return;
        }

        if (!_drawing) return;
        var p = ToImage(e.Location);
        switch (_live)
        {
            case StrokeMark s:
                var last = s.Points[^1];
                if (Math.Abs(last.X - p.X) + Math.Abs(last.Y - p.Y) >= 1.5f / _zoom) s.Points.Add(p);
                break;
            case ArrowMark a: a.B = p; break;
            case BoxMark b: b.R = RectangleF.FromLTRB(Math.Min(_down.X, p.X), Math.Min(_down.Y, p.Y), Math.Max(_down.X, p.X), Math.Max(_down.Y, p.Y)); break;
        }
        if (_tool == Tool.Crop)
        {
            var img = new RectangleF(_crop.X, _crop.Y, _crop.Width, _crop.Height);
            _cropDrag = RectangleF.Intersect(RectangleF.FromLTRB(Math.Min(_down.X, p.X), Math.Min(_down.Y, p.Y), Math.Max(_down.X, p.X), Math.Max(_down.Y, p.Y)), img);
        }
        if (_tool == Tool.Eraser) EraseAt(p);
        Invalidate(_canvas);
    }

    protected override void OnMouseLeave(EventArgs e)
    {
        if (_hover != null) { _hover = null; Invalidate(_toolbar); Invalidate(_status); }
        base.OnMouseLeave(e);
    }

    protected override void OnMouseDown(MouseEventArgs e)
    {
        if (_drawing || _selDragging || _panning) return;

        // Pan: middle button anywhere on the canvas, or Space + left drag.
        if ((e.Button == MouseButtons.Middle || (e.Button == MouseButtons.Left && _spaceDown)) && _canvas.Contains(e.Location))
        {
            _panning = true;
            _panStart = e.Location;
            _panOrigin = _view.Location;
            UpdateCursor(e.Location);
            Invalidate(_status);
            return;
        }
        if (e.Button != MouseButtons.Left) return;

        var hit = _buttons.FirstOrDefault(x => x.r.Contains(e.Location)).b;
        if (hit != null) { CommitText(); Press(hit.Id); return; }
        if (ZoomChipRect().Contains(e.Location)) { ToggleZoom(); return; }
        if (!_canvas.Contains(e.Location)) { CommitText(); return; }

        var p = ToImage(e.Location);
        _down = p;

        if (_tool == Tool.Select) { SelectDown(e, p); return; }

        if (_tool == Tool.Text)
        {
            if (_textBox != null) { CommitText(); return; }
            if (TopHit(p, m => m is TextMark) is TextMark existing) StartText(existing.At, existing);
            else if (_view.Contains(e.Location)) StartText(p, null);
            return;
        }

        if (!_view.Contains(e.Location)) { CommitText(); return; }
        switch (_tool)
        {
            case Tool.Pen:
            case Tool.Highlighter:
                var s = new StrokeMark { Color = _color, Width = StrokeWidth, Highlighter = _tool == Tool.Highlighter };
                s.Points.Add(p);
                _live = s; _drawing = true;
                break;
            case Tool.Arrow:
                _live = new ArrowMark { Color = _color, Width = StrokeWidth, A = p, B = p }; _drawing = true;
                break;
            case Tool.Box:
                _live = new BoxMark { Color = _color, Width = StrokeWidth, R = new RectangleF(p, SizeF.Empty) }; _drawing = true;
                break;
            case Tool.Eraser:
                _drawing = true; _erasedThisDrag = false;
                EraseAt(p);
                break;
            case Tool.Crop:
                _drawing = true; _cropDrag = RectangleF.Empty;
                break;
        }
        Invalidate(_canvas);
    }

    private void SelectDown(MouseEventArgs e, PointF p)
    {
        CommitText();
        _downScreen = e.Location;

        int h = HitHandle(e.Location);
        Mark? target = null;
        if (h < 0)
        {
            target = TopHit(p);
            if (target == null && _sel != null && SelRect(_sel).Contains(e.Location)) target = _sel;
            if (target == null) { if (_sel != null) SelectMark(null); return; }
            if (e.Clicks >= 2 && target is TextMark tm)
            {
                SelectMark(tm);
                StartText(tm.At, tm);
                return;
            }
            if (!ReferenceEquals(target, _sel)) SelectMark(target);
        }

        _editOrig = _sel;
        _editCopy = null;
        _handle = h;
        _selDragging = _editOrig != null;
        Invalidate(_canvas);
    }

    protected override void OnMouseUp(MouseEventArgs e)
    {
        if (_panning)
        {
            if (e.Button is MouseButtons.Middle or MouseButtons.Left)
            {
                _panning = false;
                UpdateCursor(e.Location);
                Invalidate(_status);
            }
            return;
        }

        if (e.Button != MouseButtons.Left) return;

        if (_selDragging)
        {
            _selDragging = false;
            var orig = _editOrig; var copy = _editCopy;
            _editOrig = _editCopy = null;
            if (orig != null && copy != null)
            {
                int i = _marks.IndexOf(orig);
                if (i >= 0)
                {
                    Checkpoint();
                    _marks[i] = copy;
                    _sel = copy;
                }
            }
            if (_lifted != null) { _lifted = null; InvalidateCache(); }
            Invalidate();
            UpdateCursor(e.Location);
            return;
        }

        if (!_drawing) return;
        _drawing = false;

        if (_live != null)
        {
            var m = _live; _live = null;
            bool keep = m switch
            {
                ArrowMark a => Math.Abs(a.A.X - a.B.X) + Math.Abs(a.A.Y - a.B.Y) > 3 / _zoom,
                BoxMark b => b.R.Width > 2 && b.R.Height > 2,
                _ => true,
            };
            if (keep) Commit(m); else Invalidate(_canvas);
        }
        else if (_tool == Tool.Crop)
        {
            var r = Rectangle.Round(_cropDrag);
            _cropDrag = RectangleF.Empty;
            if (r.Width >= 4 && r.Height >= 4)
            {
                Checkpoint();
                _crop = r;
                _fit = true;
                InvalidateBase();
                LayoutView();
                Flash("Cropped. Ctrl+Z to undo");
            }
            Invalidate();
        }
        Invalidate(_toolbar);
    }

    protected override void OnMouseWheel(MouseEventArgs e)
    {
        base.OnMouseWheel(e);
        if (e.Delta == 0) return;
        var mods = ModifierKeys;
        if ((mods & Keys.Control) != 0)
        {
            float z = _zoom * MathF.Pow(1.2f, e.Delta / 120f);
            if ((_zoom < 1 && z > 1) || (_zoom > 1 && z < 1)) z = 1; // pause at 100% on the way through
            ZoomAt(z, _canvas.Contains(e.Location) ? e.Location : CanvasCentre);
            return;
        }
        int amount = (int)Math.Round(e.Delta / 120f * R(80));
        if ((mods & Keys.Shift) != 0) ScrollBy(amount, 0);
        else ScrollBy(0, amount);
    }

    protected override void WndProc(ref Message m)
    {
        const int WM_MOUSEHWHEEL = 0x020E;
        if (m.Msg == WM_MOUSEHWHEEL && IsHandleCreated)
        {
            int delta = (short)(ushort)(((long)m.WParam >> 16) & 0xFFFF);
            ScrollBy(-(int)Math.Round(delta / 120f * R(80)), 0);
            m.Result = (IntPtr)1;
            return;
        }
        base.WndProc(ref m);
    }

    private void EraseAt(PointF p)
    {
        float tol = 6f / _zoom;
        for (int i = _marks.Count - 1; i >= 0; i--)
        {
            if (!_marks[i].Hit(p, tol)) continue;
            if (!_erasedThisDrag) { Checkpoint(); _erasedThisDrag = true; }
            if (ReferenceEquals(_marks[i], _sel)) _sel = null;
            _marks.RemoveAt(i);
            InvalidateCache();
            Invalidate(_canvas); Invalidate(_toolbar);
            return;
        }
    }

    // ---------------------------------------------------------------- text tool

    /// <summary>
    /// Starts in-place text entry: for a new mark at <paramref name="at"/>, or on an existing one to edit it.
    /// An off-screen TextBox only collects keystrokes; the text, caret and outline are painted on the canvas
    /// exactly as the finished mark will look.
    /// </summary>
    private void StartText(PointF at, TextMark? editing)
    {
        CancelText();
        _textEditing = editing;
        _textAt = editing?.At ?? at;
        _textSize = editing?.Size ?? TextSize;
        _textColor = editing?.Color ?? _color;
        if (editing != null) { _lifted = editing; InvalidateCache(); }

        _textBox = new TextBox
        {
            Multiline = true,
            AcceptsReturn = true,
            BorderStyle = BorderStyle.None,
            Bounds = new Rectangle(-4000, -4000, 200, 40), // off-screen: input only
            TabStop = false,
            Text = (editing?.Text ?? "").Replace("\n", "\r\n"),
        };
        _textBox.KeyDown += (_, k) =>
        {
            if (k.KeyCode == Keys.Enter && !k.Shift) { k.SuppressKeyPress = true; CommitText(); }
            else if (k.KeyCode == Keys.Escape) { k.SuppressKeyPress = true; CancelText(); }
            else if (k.KeyCode == Keys.A && k.Control) { k.SuppressKeyPress = true; _textBox?.SelectAll(); }
        };
        _textBox.KeyUp += (_, _) => TextActivity();   // caret moves (arrows, Home, End)
        _textBox.TextChanged += (_, _) => TextActivity();
        Controls.Add(_textBox);
        _textBox.Focus();
        _textBox.SelectionStart = _textBox.Text.Length;
        _caretOn = true;
        _caretTimer.Start();
        Invalidate(_canvas);
    }

    private void PositionTextBox() { /* the input box lives off-screen; the canvas repaint shows the text */ }

    private void TextActivity()
    {
        _caretOn = true;
        _caretTimer.Stop(); _caretTimer.Start();
        Invalidate(_canvas);
    }

    /// <summary>The mark as it would be committed now (CRLF from the TextBox normalised to LF).</summary>
    private TextMark? DraftText() => _textBox == null ? null : new TextMark
    {
        Text = _textBox.Text.Replace("\r\n", "\n"),
        At = _textAt,
        Size = _textSize,
        Color = _textColor,
    };

    private static readonly Bitmap MeasureBmp = new(1, 1);

    /// <summary>Caret position (image coordinates, top of line) and line height for a character index.</summary>
    private (PointF top, float height) CaretAt(string text, int index)
    {
        index = Math.Clamp(index, 0, text.Length);
        string before = text[..index].Replace("\r\n", "\n");
        int line = before.Count(ch => ch == '\n');
        string lineText = before[(before.LastIndexOf('\n') + 1)..];
        using var fam = new FontFamily(Theme.FontFamilyStrong);
        float lh = _textSize * fam.GetLineSpacing(FontStyle.Regular) / fam.GetEmHeight(FontStyle.Regular);
        float w = 0;
        if (lineText.Length > 0)
        {
            using var g = Graphics.FromImage(MeasureBmp);
            using var font = new Font(fam, _textSize, FontStyle.Regular, GraphicsUnit.Pixel);
            using var sf = (StringFormat)StringFormat.GenericTypographic.Clone();
            sf.FormatFlags |= StringFormatFlags.MeasureTrailingSpaces;
            w = g.MeasureString(lineText, font, PointF.Empty, sf).Width;
        }
        return (new PointF(_textAt.X + w, _textAt.Y + line * lh), lh);
    }

    /// <summary>Live text: drawn like the final mark, with a dashed outline hugging it and a blinking caret.</summary>
    private void DrawTextEditing(Graphics g)
    {
        var draft = DraftText();
        if (draft == null || _textBox == null) return;

        var state = g.Save();
        g.SmoothingMode = SmoothingMode.AntiAlias;
        ApplyImageTransform(g, _view.Location);
        if (draft.Text.Length > 0) draft.Draw(g);
        g.Restore(state);

        // Outline: text bounds (or an empty line's box), grown by the contrasting edge and a little air.
        var (caretTop, lh) = CaretAt(_textBox.Text, _textBox.SelectionStart);
        RectangleF b = draft.Text.Trim().Length > 0 ? draft.Bounds() : new RectangleF(_textAt, new SizeF(_textSize * 0.6f, lh));
        var endCaret = CaretAt(_textBox.Text, _textBox.Text.Length);
        b = RectangleF.Union(b, new RectangleF(_textAt, new SizeF(1, endCaret.top.Y + endCaret.height - _textAt.Y)));
        b = RectangleF.Union(b, new RectangleF(caretTop, new SizeF(1, lh)));
        float edge = Math.Max(2f, _textSize / 9f) / 2;
        b.Inflate(edge, edge);
        var r = ToScreenF(b);
        r.Inflate(R(5), R(4));

        g.SmoothingMode = SmoothingMode.AntiAlias;
        using (var halo = new Pen(Color.FromArgb(60, 0, 0, 0), Math.Max(3f, 3f * _s)))
            g.DrawRectangle(halo, r.X, r.Y, r.Width, r.Height);
        using (var dash = new Pen(Theme.Signal, Math.Max(1f, 1.25f * _s)) { DashPattern = new[] { 4f, 3f } })
            g.DrawRectangle(dash, r.X, r.Y, r.Width, r.Height);

        // Selection highlight (Shift+arrows, Ctrl+A), one band per line.
        if (_textBox.SelectionLength > 0)
        {
            using var sel = new SolidBrush(Color.FromArgb(90, Theme.Signal));
            int s0 = _textBox.SelectionStart, s1 = s0 + _textBox.SelectionLength;
            var text = _textBox.Text;
            int lineStart = 0;
            while (lineStart <= text.Length)
            {
                int nl = text.IndexOf("\r\n", lineStart, StringComparison.Ordinal);
                int lineEnd = nl < 0 ? text.Length : nl;
                int a = Math.Max(s0, lineStart), z = Math.Min(s1, lineEnd);
                if (a < z || (a == z && s0 < lineStart && s1 > lineEnd))
                {
                    var pa = CaretAt(text, a); var pz = CaretAt(text, z);
                    var sa = ToScreenF(pa.top); var sz = ToScreenF(pz.top);
                    g.FillRectangle(sel, sa.X, sa.Y, Math.Max(R(3), sz.X - sa.X), pa.height * _zoom);
                }
                if (nl < 0) break;
                lineStart = nl + 2;
            }
        }

        if (_caretOn && _textBox.SelectionLength == 0)
        {
            var c = ToScreenF(caretTop);
            float w = Math.Max(1.5f, 2f * _s);
            using var caret = new SolidBrush(Theme.Signal);
            g.FillRectangle(caret, c.X - w / 2, c.Y + lh * _zoom * 0.08f, w, lh * _zoom * 0.84f);
        }
        g.SmoothingMode = SmoothingMode.None;
    }

    private void CommitText()
    {
        if (_textBox == null) return;
        var text = _textBox.Text.Replace("\r\n", "\n").Trim();
        var tb = _textBox; _textBox = null;
        Controls.Remove(tb); tb.Dispose();
        _caretTimer.Stop();

        var orig = _textEditing;
        _textEditing = null;
        if (orig != null)
        {
            _lifted = null;
            InvalidateCache();
            int i = _marks.IndexOf(orig);
            if (i >= 0 && text != orig.Text)
            {
                Checkpoint();
                if (text.Length == 0)
                {
                    _marks.RemoveAt(i);
                    if (ReferenceEquals(_sel, orig)) _sel = null;
                }
                else
                {
                    var c = (TextMark)orig.Clone();
                    c.Text = text;
                    _marks[i] = c;
                    if (ReferenceEquals(_sel, orig)) _sel = c;
                }
            }
            Invalidate();
        }
        else if (text.Length > 0) Commit(new TextMark { Text = text, At = _textAt, Size = _textSize, Color = _textColor });
        else Invalidate(_canvas);
        Focus();
    }

    private void CancelText()
    {
        if (_textBox == null) return;
        var tb = _textBox; _textBox = null;
        Controls.Remove(tb); tb.Dispose();
        _caretTimer.Stop();
        Invalidate(_canvas);
        if (_textEditing != null)
        {
            _textEditing = null;
            _lifted = null;
            InvalidateCache();
            Invalidate();
        }
        Focus();
    }

    // ---------------------------------------------------------------- commands

    private void SetTool(Tool t)
    {
        CommitText();
        if (_selDragging) CancelSelectionDrag();
        if (t != Tool.Select) _sel = null;
        _tool = t;
        Invalidate();
    }

    private void SetColor(int i)
    {
        _color = Swatches[i];
        RecolorSelected(_color);
        Invalidate(_toolbar);
    }

    private void SetSize(int i)
    {
        _size = i;
        ResizeSelected(i);
        Invalidate(_toolbar);
    }

    private void Press(string id)
    {
        var t = Tools.FirstOrDefault(x => x.id == id);
        if (t.id != null) { SetTool(t.tool); return; }
        if (id.StartsWith("color")) { SetColor(id[5] - '0'); return; }
        if (id.StartsWith("size")) { SetSize(id[4] - '0'); return; }
        switch (id)
        {
            case "undo": Undo(); break;
            case "redo": Redo(); break;
            case "copy": Copy(); break;
            case "save": Save(false); break;
        }
        Invalidate(_toolbar);
    }

    private void Copy()
    {
        CommitText();
        using var img = Render();
        Flash(Output.CopyToClipboard(img, false) ? "Copied to clipboard" : "Clipboard is busy. Try again.");
    }

    private bool Save(bool saveAs)
    {
        CommitText();
        string? target = _path;
        if (saveAs || target == null)
        {
            using var dlg = new SaveFileDialog
            {
                Filter = "PNG image|*.png|JPEG image|*.jpg",
                FileName = target != null ? Path.GetFileName(target) : $"Snip Pro {DateTime.Now:yyyy-MM-dd HHmmss}.png",
                InitialDirectory = target != null ? Path.GetDirectoryName(target) : Settings.DefaultFolder,
            };
            if (dlg.ShowDialog(this) != DialogResult.OK) return false;
            target = dlg.FileName;
        }
        try
        {
            using var img = Render();
            var fmt = target.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase) || target.EndsWith(".jpeg", StringComparison.OrdinalIgnoreCase)
                ? ImageFormat.Jpeg : ImageFormat.Png;
            img.Save(target, fmt);
            _path = target;
            _dirty = false;
            Text = $"Snip Pro markup  {Path.GetFileName(target)}";
            Flash($"Saved {Path.GetFileName(target)}");
            return true;
        }
        catch (Exception ex)
        {
            Log.Write("editor save: " + ex.Message);
            Flash("Couldn't save there. Try Save as with Ctrl+Shift+S.");
            return false;
        }
    }

    private void Flash(string msg)
    {
        _flash = msg;
        _flashTimer.Stop(); _flashTimer.Start();
        Invalidate(_status);
    }

    protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
    {
        if (_textBox != null && _textBox.Focused && (keyData & Keys.Control) == 0) return base.ProcessCmdKey(ref msg, keyData);

        switch (keyData)
        {
            case Keys.Control | Keys.Z: Undo(); Invalidate(); return true;
            case Keys.Control | Keys.Y:
            case Keys.Control | Keys.Shift | Keys.Z: Redo(); Invalidate(); return true;
            case Keys.Control | Keys.C:
                if (_textBox != null && _textBox.Focused && _textBox.SelectionLength > 0) break;
                Copy(); return true;
            case Keys.Control | Keys.S: Save(false); return true;
            case Keys.Control | Keys.Shift | Keys.S: Save(true); return true;

            case Keys.Control | Keys.Oemplus:
            case Keys.Control | Keys.Shift | Keys.Oemplus:
            case Keys.Control | Keys.Add: ZoomStep(+1); return true;
            case Keys.Control | Keys.OemMinus:
            case Keys.Control | Keys.Subtract: ZoomStep(-1); return true;
            case Keys.Control | Keys.D0:
            case Keys.Control | Keys.NumPad0: FitToWindow(); return true;
            case Keys.Control | Keys.D1:
            case Keys.Control | Keys.NumPad1: ZoomAt(1f, CanvasCentre); return true;

            case Keys.Escape:
                if (_selDragging) { CancelSelectionDrag(); return true; }
                if (_drawing) { _drawing = false; _live = null; _cropDrag = RectangleF.Empty; Invalidate(); return true; }
                if (_sel != null) { SelectMark(null); return true; }
                break;
        }

        if (_textBox == null && (keyData & (Keys.Control | Keys.Alt)) == 0)
        {
            if (keyData == Keys.Space)
            {
                if (!_spaceDown) { _spaceDown = true; UpdateCursor(PointToClient(Cursor.Position)); Invalidate(_status); }
                return true;
            }
            if ((keyData == Keys.Delete || keyData == Keys.Back) && _sel != null && _tool == Tool.Select && !_selDragging) { DeleteSelected(); return true; }

            var key = (keyData & Keys.KeyCode).ToString();
            if ((keyData & Keys.Shift) == 0)
            {
                var t = Tools.FirstOrDefault(x => x.key == key);
                if (t.id != null) { SetTool(t.tool); return true; }
            }
            if (keyData is >= Keys.D1 and <= Keys.D6) { SetColor(keyData - Keys.D1); return true; }
        }
        return base.ProcessCmdKey(ref msg, keyData);
    }

    protected override void OnKeyUp(KeyEventArgs e)
    {
        base.OnKeyUp(e);
        if (e.KeyCode == Keys.Space && _spaceDown)
        {
            _spaceDown = false;
            UpdateCursor(PointToClient(Cursor.Position));
            Invalidate(_status);
        }
    }

    protected override void OnDeactivate(EventArgs e)
    {
        base.OnDeactivate(e);
        if (_spaceDown) { _spaceDown = false; Invalidate(_status); }
    }

    // ---------------------------------------------------------------- closing

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        CommitText();
        if (_dirty)
        {
            // Keep the snip and the clipboard in step with the markup, no prompt needed.
            try
            {
                using var img = Render();
                Output.CopyToClipboard(img, false);
                if (_path != null) img.Save(_path, _path.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase) ? ImageFormat.Jpeg : ImageFormat.Png);
            }
            catch (Exception ex) { Log.Write("editor close save: " + ex.Message); }
        }
        base.OnFormClosing(e);
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _cache?.Dispose();
        _baseLayer?.Dispose();
        _base.Dispose();
        _flashTimer.Dispose();
        _refineTimer.Dispose();
        _caretTimer.Dispose();
        _ui?.Dispose(); _uiStrong?.Dispose();
        base.OnFormClosed(e);
    }
}

// ---------------------------------------------------------------- toolbar icons

internal static class Icons
{
    public static void Draw(Graphics g, string id, Rectangle box, Color c, float u, Color? swatch)
    {
        float cx = box.X + box.Width / 2f, cy = box.Y + box.Height / 2f;
        using var pen = new Pen(c, 1.6f * u) { LineJoin = LineJoin.Round, StartCap = LineCap.Round, EndCap = LineCap.Round };
        using var brush = new SolidBrush(c);

        switch (id)
        {
            case "select":
            {
                // classic arrow pointer, tip at upper left
                float ox = cx - 4.6f * u, oy = cy - 8.2f * u;
                PointF P(float x, float y) => new(ox + x * u, oy + y * u);
                g.DrawPolygon(pen, new[] { P(0, 0), P(0, 14), P(3.5f, 10.7f), P(6.1f, 16.3f), P(8.4f, 15.3f), P(5.8f, 9.7f), P(10.4f, 9.7f) });
                break;
            }
            case "pen":
            {
                // diagonal pen body with a tip in the current colour
                var pts = new[] { new PointF(cx + 6 * u, cy - 8 * u), new PointF(cx + 9 * u, cy - 5 * u), new PointF(cx - 4 * u, cy + 8 * u), new PointF(cx - 8 * u, cy + 9 * u), new PointF(cx - 7 * u, cy + 5 * u) };
                g.DrawPolygon(pen, pts);
                if (swatch is { } sc) { using var sb = new SolidBrush(sc); g.FillPolygon(sb, new[] { new PointF(cx - 5.5f * u, cy + 6.5f * u), new PointF(cx - 8 * u, cy + 9 * u), new PointF(cx - 7.3f * u, cy + 5.6f * u) }); }
                break;
            }
            case "hl":
            {
                var pts = new[] { new PointF(cx + 3 * u, cy - 9 * u), new PointF(cx + 8 * u, cy - 4 * u), new PointF(cx - 1 * u, cy + 5 * u), new PointF(cx - 6 * u, cy) };
                g.DrawPolygon(pen, pts);
                g.DrawLine(pen, cx - 6 * u, cy, cx - 8 * u, cy + 4 * u);
                g.DrawLine(pen, cx - 8 * u, cy + 4 * u, cx - 1 * u, cy + 5 * u);
                if (swatch is { } sc) { using var sb = new SolidBrush(Color.FromArgb(200, sc)); g.FillRectangle(sb, cx - 9 * u, cy + 7.5f * u, 18 * u, 2.5f * u); }
                break;
            }
            case "arrow":
                g.DrawLine(pen, cx - 7 * u, cy + 7 * u, cx + 6 * u, cy - 6 * u);
                g.DrawLines(pen, new[] { new PointF(cx - 1 * u, cy - 7 * u), new PointF(cx + 7 * u, cy - 7 * u), new PointF(cx + 7 * u, cy + 1 * u) });
                break;
            case "box":
                g.DrawRectangle(pen, cx - 8 * u, cy - 6 * u, 16 * u, 12 * u);
                break;
            case "text":
                g.DrawLine(pen, cx - 7 * u, cy - 7 * u, cx + 7 * u, cy - 7 * u);
                g.DrawLine(pen, cx, cy - 7 * u, cx, cy + 8 * u);
                g.DrawLine(pen, cx - 3 * u, cy + 8 * u, cx + 3 * u, cy + 8 * u);
                break;
            case "eraser":
            {
                var pts = new[] { new PointF(cx - 9 * u, cy + 3 * u), new PointF(cx + 1 * u, cy - 7 * u), new PointF(cx + 8 * u, cy), new PointF(cx + 1 * u, cy + 7 * u), new PointF(cx - 5 * u, cy + 7 * u) };
                g.DrawPolygon(pen, pts);
                g.DrawLine(pen, cx - 4 * u, cy - 2 * u, cx + 4 * u, cy + 6 * u);
                g.DrawLine(pen, cx + 1 * u, cy + 7 * u, cx + 9 * u, cy + 7 * u);
                break;
            }
            case "crop":
                g.DrawLines(pen, new[] { new PointF(cx - 5 * u, cy - 9 * u), new PointF(cx - 5 * u, cy + 5 * u), new PointF(cx + 9 * u, cy + 5 * u) });
                g.DrawLines(pen, new[] { new PointF(cx - 9 * u, cy - 5 * u), new PointF(cx + 5 * u, cy - 5 * u), new PointF(cx + 5 * u, cy + 9 * u) });
                break;
            case "undo":
            case "redo":
            {
                var state = g.Save();
                if (id == "redo") { g.TranslateTransform(cx * 2, 0); g.ScaleTransform(-1, 1); }
                g.DrawArc(pen, cx - 5 * u, cy - 5 * u, 13 * u, 11 * u, 180, 230);
                g.DrawLines(pen, new[] { new PointF(cx - 8 * u, cy - 4 * u), new PointF(cx - 5 * u, cy + 1 * u), new PointF(cx - 0.5f * u, cy - 2.5f * u) });
                g.Restore(state);
                break;
            }
            case "copy":
                g.DrawRectangle(pen, cx - 4 * u, cy - 4 * u, 11 * u, 12 * u);
                g.DrawLines(pen, new[] { new PointF(cx - 7 * u, cy + 4 * u), new PointF(cx - 7 * u, cy - 8 * u), new PointF(cx + 3 * u, cy - 8 * u) });
                break;
            case "save":
                g.DrawLine(pen, cx, cy - 8 * u, cx, cy + 3 * u);
                g.DrawLines(pen, new[] { new PointF(cx - 4.5f * u, cy - 1.5f * u), new PointF(cx, cy + 3 * u), new PointF(cx + 4.5f * u, cy - 1.5f * u) });
                g.DrawLines(pen, new[] { new PointF(cx - 8 * u, cy + 3 * u), new PointF(cx - 8 * u, cy + 8 * u), new PointF(cx + 8 * u, cy + 8 * u), new PointF(cx + 8 * u, cy + 3 * u) });
                break;
        }
    }
}
