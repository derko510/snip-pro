using System.Drawing.Drawing2D;
using static SnipPro.Native;

namespace SnipPro;

/// <summary>Small confirmation card in the corner after each snip. Never takes focus.</summary>
internal sealed class ToastForm : Form
{
    private readonly Bitmap _thumb;
    private readonly bool _copied;
    private string? _path;
    private readonly Bitmap _full;
    private readonly float _s;
    private readonly Font _title, _body, _link;
    private readonly System.Windows.Forms.Timer _life = new() { Interval = 5000 };
    private readonly System.Windows.Forms.Timer _fade = new() { Interval = 15 };
    private Rectangle _thumbRect, _closeRect, _openLink, _folderLink;
    private int _hover = -1; // 0 open, 1 folder, 2 close, 3 body

    public ToastForm(Bitmap image, bool copied, string? savedPath, Rectangle snipScreenRect)
    {
        _full = new Bitmap(image);
        _copied = copied;
        _path = savedPath;

        var center = new Point(snipScreenRect.X + snipScreenRect.Width / 2, snipScreenRect.Y + snipScreenRect.Height / 2);
        var area = Screen.FromPoint(center).WorkingArea;
        _s = ScaleAt(center);

        _title = new Font(Theme.FontFamilyStrong, 16f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _body = new Font(Theme.FontFamily, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _link = new Font(Theme.FontFamilyStrong, 13f * _s, FontStyle.Regular, GraphicsUnit.Pixel);

        int w = R(372), h = R(100);
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        TopMost = true;
        StartPosition = FormStartPosition.Manual;
        AutoScaleMode = AutoScaleMode.None;
        BackColor = Theme.Surface;
        Bounds = new Rectangle(area.Right - w - R(16), area.Bottom - h - R(16), w, h);
        Opacity = 0;
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);

        _thumbRect = new Rectangle(R(12), R(12), R(108), h - R(24));
        _thumb = MakeThumb(image, _thumbRect.Size);
        _closeRect = new Rectangle(w - R(34), R(8), R(26), R(26));
        int tx = _thumbRect.Right + R(14);
        var openSz = TextRenderer.MeasureText("Mark up", _link);
        _openLink = new Rectangle(tx, h - R(14) - openSz.Height, openSz.Width, openSz.Height);
        var folderText = _path != null ? "Show in folder" : "Save as…";
        var fSz = TextRenderer.MeasureText(folderText, _link);
        _folderLink = new Rectangle(_openLink.Right + R(14), _openLink.Y, fSz.Width, fSz.Height);

        _life.Tick += (_, _) => { if (!Bounds.Contains(Cursor.Position)) Close(); };
        _fade.Tick += (_, _) => { Opacity = Math.Min(1, Opacity + 0.2); if (Opacity >= 1) _fade.Stop(); };
    }

    private int R(float v) => (int)Math.Round(v * _s);

    protected override bool ShowWithoutActivation => true;

    protected override CreateParams CreateParams
    {
        get { var cp = base.CreateParams; cp.ExStyle |= WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE; return cp; }
    }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        SetWindowDisplayAffinity(Handle, WDA_EXCLUDEFROMCAPTURE); // never appears in the next snip
        RoundCorners(Handle);
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        _fade.Start();
        _life.Start();
    }

    protected override void WndProc(ref Message m)
    {
        if (m.Msg == WM_MOUSEACTIVATE) { m.Result = (IntPtr)MA_NOACTIVATE; return; }
        if (m.Msg == WM_DPICHANGED) { m.Result = IntPtr.Zero; return; }
        base.WndProc(ref m);
    }

    private static Bitmap MakeThumb(Bitmap src, Size box)
    {
        var bmp = new Bitmap(box.Width, box.Height);
        using var g = Graphics.FromImage(bmp);
        g.Clear(Color.FromArgb(0x14, 0x15, 0x19));
        g.InterpolationMode = InterpolationMode.HighQualityBicubic;
        g.PixelOffsetMode = PixelOffsetMode.HighQuality;
        float k = Math.Min((float)box.Width / src.Width, (float)box.Height / src.Height);
        k = Math.Min(k, 1f);
        float w = src.Width * k, h = src.Height * k;
        g.DrawImage(src, (box.Width - w) / 2, (box.Height - h) / 2, w, h);
        return bmp;
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;
        g.Clear(Theme.Surface);
        using (var edge = new Pen(Theme.Edge, 1)) g.DrawRectangle(edge, 0, 0, Width - 1, Height - 1);

        g.DrawImageUnscaled(_thumb, _thumbRect.Location);
        using (var tp = new Pen(Theme.Signal, Math.Max(1.5f, 1.5f * _s)))
            g.DrawRectangle(tp, _thumbRect);

        int tx = _thumbRect.Right + R(14);
        using var text = new SolidBrush(Theme.Text);
        using var dim = new SolidBrush(Theme.TextDim);
        string title = _copied ? "Copied" : "Clipboard busy";
        Theme.DrawText(g, title, _title, new Rectangle(tx, R(14), _closeRect.Left - tx, _title.Height + R(4)), Theme.Text);

        string sub = _path != null ? Path.GetFileName(_path) : (_copied ? "Not saved to disk" : "Another app has it locked. Snip again.");
        var subRect = new RectangleF(tx, R(14) + _title.Height + R(3), _closeRect.Left - tx + R(20), _body.Height + 2);
        Theme.DrawText(g, sub, _body, Rectangle.Round(subRect), Theme.TextDim, TextFormatFlags.EndEllipsis);

        DrawLink(g, "Mark up", _openLink, _hover == 0);
        DrawLink(g, _path != null ? "Show in folder" : "Save as…", _folderLink, _hover == 1);

        if (_hover == 2)
        {
            using var hb = new SolidBrush(Theme.SurfaceHover);
            using var hp = Theme.Rounded(_closeRect, R(6));
            g.FillPath(hb, hp);
        }
        using (var xp = new Pen(_hover == 2 ? Theme.Text : Theme.TextDim, 1.5f * _s))
        {
            var c = new PointF(_closeRect.X + _closeRect.Width / 2f, _closeRect.Y + _closeRect.Height / 2f);
            float a = 4.5f * _s;
            g.DrawLine(xp, c.X - a, c.Y - a, c.X + a, c.Y + a);
            g.DrawLine(xp, c.X + a, c.Y - a, c.X - a, c.Y + a);
        }
    }

    private void DrawLink(Graphics g, string s, Rectangle r, bool hover)
    {
        TextRenderer.DrawText(g, s, _link, r, Theme.Signal, TextFormatFlags.NoPadding | TextFormatFlags.Left);
        if (hover)
        {
            using var u = new Pen(Theme.Signal, 1);
            g.DrawLine(u, r.Left, r.Bottom, r.Right, r.Bottom);
        }
    }

    private int Hit(Point p)
    {
        if (Rectangle.Inflate(_openLink, R(4), R(4)).Contains(p)) return 0;
        if (Rectangle.Inflate(_folderLink, R(4), R(4)).Contains(p)) return 1;
        if (_closeRect.Contains(p)) return 2;
        return 3;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        int h = Hit(e.Location);
        if (h != _hover) { _hover = h; Cursor = h == 3 ? Cursors.Default : Cursors.Hand; Invalidate(); }
        base.OnMouseMove(e);
    }

    protected override void OnMouseLeave(EventArgs e)
    {
        _hover = -1; Invalidate();
        base.OnMouseLeave(e);
    }

    protected override void OnMouseClick(MouseEventArgs e)
    {
        if (e.Button != MouseButtons.Left) return;
        switch (Hit(e.Location))
        {
            case 0: case 3: OpenImage(); break;
            case 1:
                if (_path != null) Output.Reveal(_path);
                else SaveAs();
                break;
        }
        Close();
    }

    private void OpenImage() => TrayApp.OpenEditor(_full, _path);

    private void SaveAs()
    {
        _life.Stop();
        using var dlg = new SaveFileDialog
        {
            Filter = "PNG image|*.png|JPEG image|*.jpg",
            FileName = $"Snip Pro {DateTime.Now:yyyy-MM-dd HHmmss}.png",
            InitialDirectory = Settings.DefaultFolder,
        };
        if (dlg.ShowDialog() == DialogResult.OK)
        {
            var fmt = dlg.FileName.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase)
                ? System.Drawing.Imaging.ImageFormat.Jpeg : System.Drawing.Imaging.ImageFormat.Png;
            _full.Save(dlg.FileName, fmt);
        }
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _life.Dispose(); _fade.Dispose();
        _thumb.Dispose(); _full.Dispose();
        _title.Dispose(); _body.Dispose(); _link.Dispose();
        base.OnFormClosed(e);
    }
}
