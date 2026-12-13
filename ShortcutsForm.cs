using System.Drawing.Drawing2D;
using static SnipPro.Native;

namespace SnipPro;

/// <summary>
/// "Keyboard shortcuts" window. Click a shortcut, press the new keys. Keys are recorded through the
/// global keyboard hook so combos Windows normally grabs (Win+Shift+S, Win+Alt+...) can be captured.
/// </summary>
internal sealed class ShortcutsForm : Form
{
    private static readonly (HotkeyAction action, string label)[] Rows =
    {
        (HotkeyAction.Snip, "New snip"),
        (HotkeyAction.SnipWindow, "Window snip"),
        (HotkeyAction.SnipFullScreen, "Full-screen snip"),
        (HotkeyAction.MarkUpLast, "Mark up last snip"),
    };

    private readonly Settings _settings;
    private readonly KeyboardHook _hook;
    private readonly Action _changed;

    private float _s = 1;
    private Font _title = null!, _body = null!, _key = null!;
    private readonly Rectangle[] _pill = new Rectangle[Rows.Length];
    private readonly Rectangle[] _clear = new Rectangle[Rows.Length];
    private Rectangle _reset, _done;
    private int _recording = -1;
    private string _hover = "";
    private string _note = "";
    private bool _noteIsError;

    public ShortcutsForm(Settings settings, KeyboardHook hook, Action changed)
    {
        _settings = settings;
        _hook = hook;
        _changed = changed;

        Text = "Keyboard shortcuts";
        Icon = Theme.MakeIcon(32);
        BackColor = Theme.Surface;
        FormBorderStyle = FormBorderStyle.FixedSingle;
        MaximizeBox = false;
        MinimizeBox = false;
        AutoScaleMode = AutoScaleMode.None;
        StartPosition = FormStartPosition.CenterScreen;
        KeyPreview = true;
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
    }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        try
        {
            int on = 1; DwmSetWindowAttribute(Handle, 20, ref on, 4);
            int black = 0; DwmSetWindowAttribute(Handle, 35, ref black, 4);
            int edge = Theme.Edge.R | (Theme.Edge.G << 8) | (Theme.Edge.B << 16); DwmSetWindowAttribute(Handle, 34, ref edge, 4);
        }
        catch { }
        Rescale();
    }

    protected override void OnDpiChanged(DpiChangedEventArgs e)
    {
        base.OnDpiChanged(e);
        Rescale();
    }

    private int R(float v) => (int)Math.Round(v * _s);

    private void Rescale()
    {
        _s = DeviceDpi / 96f;
        _title?.Dispose(); _body?.Dispose(); _key?.Dispose();
        _title = new Font(Theme.FontFamilyStrong, 19f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _body = new Font(Theme.FontFamily, 14f * _s, FontStyle.Regular, GraphicsUnit.Pixel);
        _key = new Font(Theme.FontFamilyStrong, 13.5f * _s, FontStyle.Regular, GraphicsUnit.Pixel);

        int w = R(480), pad = R(28), rowH = R(52), top = R(96);
        for (int i = 0; i < Rows.Length; i++)
        {
            int y = top + i * rowH;
            _pill[i] = new Rectangle(w - pad - R(190), y + R(9), R(158), R(34));
            _clear[i] = new Rectangle(_pill[i].Right + R(6), y + R(13), R(26), R(26));
        }
        int footY = top + Rows.Length * rowH + R(44);
        _done = new Rectangle(w - pad - R(96), footY, R(96), R(36));
        _reset = new Rectangle(pad - R(8), footY, R(150), R(36));
        ClientSize = new Size(w, footY + R(36) + pad);
        Invalidate();
    }

    // ---------------------------------------------------------------- painting

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.Clear(Theme.Surface);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        int pad = R(28);

        Theme.DrawText(g, "Keyboard shortcuts", _title, new Rectangle(pad, R(24), Width, R(28)), Theme.Text);
        Theme.DrawText(g, "Click a shortcut, then press the new keys.", _body,
            new Rectangle(pad, R(56), ClientSize.Width - pad * 2, R(22)), Theme.TextDim, TextFormatFlags.EndEllipsis);

        using var line = new Pen(Theme.Edge, 1);
        for (int i = 0; i < Rows.Length; i++)
        {
            var p = _pill[i];
            int y = p.Y - R(9);
            if (i > 0) g.DrawLine(line, pad, y, ClientSize.Width - pad, y);
            Theme.DrawText(g, Rows[i].label, _body, new Rectangle(pad, y, R(220), R(52)), Theme.Text, TextFormatFlags.VerticalCenter);

            bool rec = _recording == i;
            bool hover = _hover == "pill" + i;
            var hk = Hotkey.Parse(_settings.GetHotkey(Rows[i].action));

            using (var path = Theme.Rounded(p, R(8)))
            {
                using var fill = new SolidBrush(rec ? Color.FromArgb(0x10, 0x1C, 0x30) : hover ? Theme.SurfaceActive : Theme.SurfaceHover);
                g.FillPath(fill, path);
                using var edge = new Pen(rec ? Theme.Signal : Theme.Edge, rec ? Math.Max(1.5f, 1.5f * _s) : 1);
                g.DrawPath(edge, path);
            }
            string text = rec ? "Press keys…" : hk?.ToString() ?? "Not set";
            var color = rec ? Theme.Signal : hk != null ? Theme.Text : Theme.TextDim;
            Theme.DrawText(g, text, rec || hk == null ? _body : _key, p, color, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);

            if (hk != null && !rec)
            {
                var c = _clear[i];
                if (_hover == "clear" + i)
                {
                    using var hb = new SolidBrush(Theme.SurfaceHover);
                    using var hp = Theme.Rounded(c, R(6));
                    g.FillPath(hb, hp);
                }
                using var x = new Pen(_hover == "clear" + i ? Theme.Text : Theme.TextDim, 1.5f * _s);
                float cx = c.X + c.Width / 2f, cy = c.Y + c.Height / 2f, a = 4.5f * _s;
                g.DrawLine(x, cx - a, cy - a, cx + a, cy + a);
                g.DrawLine(x, cx + a, cy - a, cx - a, cy + a);
            }
        }

        if (_note != "")
        {
            int ny = _pill[^1].Bottom + R(18);
            Theme.DrawText(g, _note, _body, new Rectangle(pad, ny, ClientSize.Width - pad * 2, R(22)),
                _noteIsError ? Color.FromArgb(0xFF, 0x6B, 0x60) : Theme.Signal, TextFormatFlags.EndEllipsis);
        }

        // footer
        Theme.DrawText(g, "Reset to defaults", _body, _reset, _hover == "reset" ? Theme.Text : Theme.TextDim,
            TextFormatFlags.VerticalCenter | TextFormatFlags.HorizontalCenter);
        using (var dp = Theme.Rounded(_done, R(8)))
        using (var db = new SolidBrush(_hover == "done" ? Color.FromArgb(0x4A, 0x9C, 0xFF) : Theme.Signal))
            g.FillPath(db, dp);
        Theme.DrawText(g, "Done", _key, _done, Color.White, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
    }

    // ---------------------------------------------------------------- input

    private string HitTest(Point p)
    {
        for (int i = 0; i < Rows.Length; i++)
        {
            if (_pill[i].Contains(p)) return "pill" + i;
            if (_clear[i].Contains(p) && Hotkey.Parse(_settings.GetHotkey(Rows[i].action)) != null) return "clear" + i;
        }
        if (_reset.Contains(p)) return "reset";
        if (_done.Contains(p)) return "done";
        return "";
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        var h = HitTest(e.Location);
        if (h != _hover) { _hover = h; Cursor = h == "" ? Cursors.Default : Cursors.Hand; Invalidate(); }
    }

    protected override void OnMouseLeave(EventArgs e)
    {
        _hover = ""; Invalidate();
        base.OnMouseLeave(e);
    }

    protected override void OnMouseUp(MouseEventArgs e) // release, not Click: works the same and is testable headless
    {
        if (e.Button != MouseButtons.Left) return;
        var h = HitTest(e.Location);
        if (h.StartsWith("pill")) StartRecording(h[4] - '0');
        else if (h.StartsWith("clear")) { StopRecording(); Set(h[5] - '0', ""); Note($"{Rows[h[5] - '0'].label} has no shortcut now.", false); }
        else if (h == "reset") ResetDefaults();
        else if (h == "done") Close();
        else StopRecording();
    }

    private void StartRecording(int row)
    {
        _recording = row;
        Note("Press the new keys. Esc cancels, Backspace clears.", false);
        _hook.Recorder = hk => OnRecorded(row, hk);
        Invalidate();
    }

    private void StopRecording()
    {
        if (_recording < 0) return;
        _recording = -1;
        _hook.Recorder = null;
        Invalidate();
    }

    private void OnRecorded(int row, Hotkey hk)
    {
        if (IsDisposed || _recording != row) return;
        _recording = -1;

        if (!hk.HasModifier && hk.Vk == 0x1B) { Invalidate(); return; }                 // Esc: cancel
        if (!hk.HasModifier && hk.Vk is 0x08 or 0x2E) { Set(row, ""); Note($"{Rows[row].label} has no shortcut now.", false); return; }
        if (!hk.HasModifier && !hk.SafeAlone)
        {
            Note("Add Ctrl, Alt, Shift or Win so normal typing still works.", true);
            return;
        }

        string text = hk.ToString();
        for (int i = 0; i < Rows.Length; i++)
        {
            if (i == row || Hotkey.Parse(_settings.GetHotkey(Rows[i].action)) != hk) continue;
            _settings.SetHotkey(Rows[i].action, "");
            Note($"{text} moved here from {Rows[i].label}.", false);
            Set(row, text);
            return;
        }
        Set(row, text);
        Note($"{Rows[row].label} is now {text}.", false);
    }

    private void Set(int row, string text)
    {
        _settings.SetHotkey(Rows[row].action, text);
        _changed();
        Invalidate();
    }

    private void ResetDefaults()
    {
        StopRecording();
        var d = new Settings();
        foreach (var (a, _) in Rows) _settings.SetHotkey(a, d.GetHotkey(a));
        _changed();
        Note("Shortcuts reset. New snip is Win+Shift+S.", false);
    }

    private void Note(string text, bool error)
    {
        _note = text;
        _noteIsError = error;
        Invalidate();
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _hook.Recorder = null;
        _title?.Dispose(); _body?.Dispose(); _key?.Dispose();
        base.OnFormClosed(e);
    }
}
