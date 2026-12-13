using Xunit;
using static SnipPro.Tests.Headless;

namespace SnipPro.Tests;

// ----------------------------------------------------------------------------- shortcuts text

public class HotkeyTests
{
    [Theory]
    [InlineData("Win+Shift+S")]
    [InlineData("Ctrl+Alt+X")]
    [InlineData("Print Screen")]
    [InlineData("Ctrl+Shift+F12")]
    [InlineData("Win+Alt+5")]
    public void Parses_and_prints_the_same_text(string text)
    {
        var hk = Hotkey.Parse(text);
        Assert.NotNull(hk);
        Assert.Equal(text, hk!.Value.ToString());
    }

    [Fact]
    public void Default_snip_shortcut_is_win_shift_s()
    {
        Assert.Equal(new Hotkey(true, false, false, true, 0x53), Hotkey.Parse(new Settings().HotkeySnip));
    }

    [Fact]
    public void Plain_letters_are_not_safe_alone_but_function_keys_are()
    {
        Assert.False(new Hotkey(false, false, false, false, 'A').SafeAlone);
        Assert.True(new Hotkey(false, false, false, false, 0x7B /*F12*/).SafeAlone);
        Assert.True(new Hotkey(false, false, false, false, 0x2C /*PrtSc*/).SafeAlone);
    }

    [Fact]
    public void Empty_text_means_no_shortcut() => Assert.Null(Hotkey.Parse(""));
}

// ----------------------------------------------------------------------------- keyboard hook logic

/// <summary>
/// Feeds key events straight into the hook's decision logic. No hook is installed and no real
/// input is sent, so these run without touching the keyboard.
/// </summary>
public class KeyboardHookTests
{
    private const int WIN = 0x5B, SHIFT = 0x10, CTRL = 0x11, ALT = 0x12, S = 0x53, X = 0x58, ESC = 0x1B, PRTSC = 0x2C;

    private readonly HashSet<int> _held = new();
    private readonly List<HotkeyAction> _fired = new();
    private int _masks;
    private readonly KeyboardHook _hook;

    public KeyboardHookTests()
    {
        _hook = new KeyboardHook(new InlineContext());
        _hook.KeyIsDown = vk => _held.Contains(vk);
        _hook.MaskKey = () => _masks++;
        _hook.HotkeyPressed += a => _fired.Add(a);
        _hook.Bindings = new[] { (Hotkey.Parse("Win+Shift+S")!.Value, HotkeyAction.Snip) };
    }

    private bool Down(int vk) { if (Hotkey.IsModifierVk(vk)) _held.Add(vk); return _hook.ProcessKey(vk, true, false); }
    private bool Up(int vk) { _held.Remove(vk); return _hook.ProcessKey(vk, false, true); }

    [Fact]
    public void Win_shift_s_is_swallowed_and_starts_a_snip()
    {
        Down(WIN); Down(SHIFT);
        Assert.True(Down(S));
        Assert.True(Up(S));          // its key-up is eaten too
        Up(SHIFT); Up(WIN);
        Assert.Equal(new[] { HotkeyAction.Snip }, _fired);
        Assert.Equal(1, _masks);     // Start menu stays closed
    }

    [Fact]
    public void Holding_the_keys_starts_only_one_snip()
    {
        Down(WIN); Down(SHIFT);
        for (int i = 0; i < 10; i++) Assert.True(Down(S)); // auto-repeat
        Up(S);
        Assert.Single(_fired);
    }

    [Fact]
    public void Normal_typing_is_never_blocked()
    {
        Assert.False(Down(S)); Assert.False(Up(S));
        Down(SHIFT); Assert.False(Down(S)); Assert.False(Up(S)); Up(SHIFT);
        Down(CTRL); Assert.False(Down(S)); Assert.False(Up(S)); Up(CTRL);
        Down(WIN); Down(SHIFT); Down(CTRL); Assert.False(Down(S)); Up(S); // extra modifier = different combo
        Assert.Empty(_fired);
    }

    [Fact]
    public void Twenty_snips_in_a_row_all_fire()
    {
        for (int i = 0; i < 20; i++) { Down(WIN); Down(SHIFT); Down(S); Up(S); Up(SHIFT); Up(WIN); }
        Assert.Equal(20, _fired.Count);
    }

    [Fact]
    public void Custom_shortcuts_fire_their_own_action()
    {
        _hook.Bindings = new[]
        {
            (Hotkey.Parse("Win+Shift+S")!.Value, HotkeyAction.Snip),
            (Hotkey.Parse("Ctrl+Alt+X")!.Value, HotkeyAction.SnipWindow),
        };
        Down(CTRL); Down(ALT); Assert.True(Down(X)); Up(X);
        Assert.Equal(new[] { HotkeyAction.SnipWindow }, _fired);
    }

    [Fact]
    public void Print_screen_only_snips_when_turned_on()
    {
        Assert.False(Down(PRTSC)); Up(PRTSC);
        _hook.PrintScreenEnabled = true;
        Assert.True(Down(PRTSC)); Up(PRTSC);
        Assert.Equal(new[] { HotkeyAction.Snip }, _fired);
    }

    [Fact]
    public void Esc_is_only_taken_while_snipping()
    {
        int esc = 0;
        _hook.EscapePressed += () => esc++;
        Assert.False(Down(ESC)); Up(ESC);
        _hook.InterceptEscape = true;
        Assert.True(Down(ESC)); Assert.True(Up(ESC));
        Assert.Equal(1, esc);
    }

    [Fact]
    public void Recording_captures_the_combo_instead_of_snipping()
    {
        Hotkey? recorded = null;
        _hook.Recorder = hk => recorded = hk;
        Down(WIN); Down(SHIFT); Assert.True(Down(S)); Up(S);
        Assert.Equal(Hotkey.Parse("Win+Shift+S"), recorded);
        Assert.Empty(_fired);
        Assert.Null(_hook.Recorder); // one combo only
    }
}

// ----------------------------------------------------------------------------- snipping overlay

public class OverlayTests
{
    private static OverlayForm.Result? Snip(SnipMode mode, Action<OverlayForm> act, List<Rectangle>? windows = null)
    {
        OverlayForm.Result? result = null;
        var shot = Picture(800, 600);
        var reference = new Bitmap(shot);
        var overlay = new OverlayForm(shot, new Rectangle(0, 0, 800, 600), windows ?? new List<Rectangle>(), mode);
        overlay.Completed += r => result = r;
        overlay.CreateControl(); // never shown
        act(overlay);
        if (!overlay.IsDisposed) overlay.Dispose();
        return result;
    }

    [Fact]
    public void Dragging_a_rectangle_returns_exactly_those_pixels() => Sta(() =>
    {
        var expected = Picture(800, 600);
        var r = Snip(SnipMode.Rectangle, o => Drag(o, new Point(100, 200), new Point(300, 350)));
        Assert.NotNull(r);
        Assert.Equal(new Size(201, 151), r!.Image.Size);
        foreach (var (x, y) in new[] { (0, 0), (200, 150), (57, 93) })
            Assert.Equal(expected.GetPixel(100 + x, 200 + y).ToArgb(), r.Image.GetPixel(x, y).ToArgb());
    });

    [Fact]
    public void A_click_without_a_drag_does_not_snip() => Sta(() =>
    {
        Assert.Null(Snip(SnipMode.Rectangle, o => Click(o, new Point(400, 300))));
    });

    [Fact]
    public void Right_click_cancels() => Sta(() =>
    {
        bool cancelled = false;
        var overlay = new OverlayForm(Picture(800, 600), new Rectangle(0, 0, 800, 600), new List<Rectangle>(), SnipMode.Rectangle);
        overlay.Cancelled += () => cancelled = true;
        overlay.CreateControl();
        RightClick(overlay, new Point(400, 300));
        Assert.True(cancelled);
    });

    [Fact]
    public void Window_mode_snips_the_window_under_the_cursor() => Sta(() =>
    {
        var win = new Rectangle(150, 160, 320, 240);
        var r = Snip(SnipMode.Window, o => Click(o, new Point(300, 300)), new List<Rectangle> { win });
        Assert.NotNull(r);
        Assert.Equal(win.Size, r!.Image.Size);
    });
}

// ----------------------------------------------------------------------------- markup editor

public class EditorTests
{
    private static EditorForm Open(Bitmap img)
    {
        var ed = new EditorForm(img, null);
        ed.CreateControl(); // never shown
        ed.ClientSize = new Size(1200, 900);
        Move(ed, new Point(1, 1)); // the editor lays the image out on first mouse contact
        Pump();
        return ed;
    }

    /// <summary>Screen point inside the editor for an image pixel.</summary>
    private static Point At(EditorForm ed, int x, int y)
    {
        var view = Field<Rectangle>(ed, "_view");
        float zoom = Field<float>(ed, "_zoom");
        return new Point(view.X + (int)(x * zoom), view.Y + (int)(y * zoom));
    }

    private static List<Mark> Marks(EditorForm ed) => Field<List<Mark>>(ed, "_marks");

    [Fact]
    public void Drawing_a_rectangle_burns_into_the_saved_image_and_undo_removes_it() => Sta(() =>
    {
        using var img = new Bitmap(400, 300);
        using (var g = Graphics.FromImage(img)) g.Clear(Color.White);
        using var ed = Open(img);

        Call(ed, "Press", "box");
        Drag(ed, At(ed, 50, 50), At(ed, 250, 200));
        Assert.True(Marks(ed).Count == 1, $"view={Field<Rectangle>(ed, "_view")} canvas={Field<Rectangle>(ed, "_canvas")} zoom={Field<float>(ed, "_zoom")} tool={Field<object>(ed, "_tool")} client={ed.ClientSize} at={At(ed, 50, 50)}");

        using (var out1 = ed.Render())
            Assert.NotEqual(Color.White.ToArgb(), out1.GetPixel(50, 125).ToArgb()); // left edge of the box

        Call(ed, "Undo");
        Assert.Empty(Marks(ed));
        using var out2 = ed.Render();
        Assert.Equal(Color.White.ToArgb(), out2.GetPixel(50, 125).ToArgb());
    });

    [Fact]
    public void Select_tool_moves_a_mark_as_one_undo_step() => Sta(() =>
    {
        using var img = new Bitmap(400, 300);
        using var ed = Open(img);
        Call(ed, "Press", "box");
        Drag(ed, At(ed, 50, 50), At(ed, 150, 150));
        var before = Marks(ed)[0].Bounds();

        Call(ed, "Press", "select");
        Drag(ed, At(ed, 50, 100), At(ed, 110, 140)); // grab the left edge, move right/down
        var after = Marks(ed)[0].Bounds();
        Assert.True(after.X - before.X > 40 && after.Y - before.Y > 25, $"moved from {before} to {after}");

        Call(ed, "Undo");
        Assert.Equal(before, Marks(ed)[0].Bounds());
    });

    [Fact]
    public void Crop_keeps_only_the_dragged_area() => Sta(() =>
    {
        using var img = Picture(400, 300);
        using var ed = Open(img);
        Call(ed, "Press", "crop");
        Drag(ed, At(ed, 100, 50), At(ed, 300, 250));
        using var output = ed.Render();
        Assert.InRange(output.Width, 195, 205);
        Assert.InRange(output.Height, 195, 205);
    });

    [Fact]
    public void Eraser_removes_a_mark() => Sta(() =>
    {
        using var img = new Bitmap(400, 300);
        using var ed = Open(img);
        Call(ed, "Press", "arrow");
        Drag(ed, At(ed, 50, 150), At(ed, 350, 150));
        Assert.Single(Marks(ed));
        Call(ed, "Press", "eraser");
        Click(ed, At(ed, 200, 150));
        Assert.Empty(Marks(ed));
    });
}

// ----------------------------------------------------------------------------- shortcuts window

public class ShortcutsWindowTests
{
    [Fact]
    public void Recording_a_new_shortcut_saves_it() => Sta(() =>
    {
        var settings = new Settings();
        var hook = new KeyboardHook(new InlineContext());
        var held = new HashSet<int>();
        hook.KeyIsDown = vk => held.Contains(vk);
        hook.MaskKey = () => { };
        int changes = 0;

        using var form = new ShortcutsForm(settings, hook, () => changes++);
        _ = form.Handle; // create the window (hidden) so its layout exists
        var pills = Field<Rectangle[]>(form, "_pill");

        Click(form, Center(pills[1]));            // "Window snip"
        Assert.NotNull(hook.Recorder);
        held.Add(0x11); held.Add(0x12);           // Ctrl+Alt held
        hook.ProcessKey(0x57 /*W*/, true, false); // delivered through the hook, not the real keyboard
        Pump();

        Assert.Equal("Ctrl+Alt+W", settings.HotkeyWindow);
        Assert.Equal(1, changes);
    });

    [Fact]
    public void A_plain_letter_is_refused() => Sta(() =>
    {
        var settings = new Settings();
        var hook = new KeyboardHook(new InlineContext()) { KeyIsDown = _ => false, MaskKey = () => { } };
        using var form = new ShortcutsForm(settings, hook, () => { });
        _ = form.Handle;
        Click(form, Center(Field<Rectangle[]>(form, "_pill")[0]));
        hook.ProcessKey('Q', true, false);
        Pump();
        Assert.Equal("Win+Shift+S", settings.HotkeySnip); // unchanged
    });

    private static Point Center(Rectangle r) => new(r.X + r.Width / 2, r.Y + r.Height / 2);
}

// ----------------------------------------------------------------------------- capture and files

public class CaptureAndFileTests
{
    [Fact]
    public void Screen_capture_covers_every_monitor_and_is_not_blank()
    {
        using var bmp = ScreenGrab.CaptureVirtualScreen(out var bounds);
        Assert.Equal(SystemInformation.VirtualScreen.Size, bmp.Size);
        Assert.Equal(SystemInformation.VirtualScreen, bounds);
        var colours = new HashSet<int>();
        for (int i = 0; i < 400; i++) colours.Add(bmp.GetPixel(i * 37 % bmp.Width, i * 53 % bmp.Height).ToArgb());
        Assert.True(colours.Count > 5, "capture looks blank");
    }

    [Fact]
    public void Ten_captures_in_a_row_all_succeed_quickly()
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        for (int i = 0; i < 10; i++) { using var b = ScreenGrab.CaptureVirtualScreen(out _); }
        Assert.True(sw.ElapsedMilliseconds < 10 * 400, $"10 captures took {sw.ElapsedMilliseconds} ms");
    }

    [Fact]
    public void Saving_never_overwrites_an_existing_snip()
    {
        var dir = Path.Combine(Path.GetTempPath(), "snipex-test-" + Guid.NewGuid().ToString("N"));
        try
        {
            using var img = Picture(20, 20);
            var a = Output.SaveTo(img, dir);
            var b = Output.SaveTo(img, dir);
            Assert.NotEqual(a, b);
            Assert.True(File.Exists(a) && File.Exists(b));
        }
        finally { Directory.Delete(dir, true); }
    }
}

internal sealed class FakeHost : IAppHost
{
    public Settings Settings { get; } = new() { SaveFolder = Path.Combine(Path.GetTempPath(), "SnipProTest-" + Guid.NewGuid().ToString("N")) };
    public bool StartupOn { get; set; } = true;
    public List<SnipMode?> Snips { get; } = new();
    public int Changes, Shortcuts, Quits;
    public void Snip(SnipMode? mode) => Snips.Add(mode);
    public void SettingsChanged() => Changes++;
    public void OpenShortcuts() => Shortcuts++;
    public void ToggleStartup() => StartupOn = !StartupOn;
    public void ToggleAdmin() { }
    public void Quit() => Quits++;
}

public class MainWindowTests
{
    private static MainForm Open(FakeHost host, int w = 820, int h = 680)
    {
        var f = new MainForm(host);
        _ = f.Handle;
        f.ClientSize = new Size(w, h);
        Pump();
        return f;
    }

    private static Point Center(MainForm f, string id)
    {
        var r = f.HitRect(id);
        Assert.False(r.IsEmpty, $"no '{id}' on the page; have: {string.Join(", ", f.HitIds)}");
        return new Point(r.X + r.Width / 2, r.Y + r.Height / 2);
    }

    private static void Load(MainForm f)
    {
        var t = f.ReloadRecent();
        var until = DateTime.UtcNow.AddSeconds(15);
        while (!t.IsCompleted && DateTime.UtcNow < until) Pump();
        Pump();
    }

    [Fact]
    public void Clicking_new_snip_starts_a_snip() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        Click(f, Center(f, "snip"));
        Assert.Equal(new SnipMode?[] { null }, host.Snips);
    });

    [Fact]
    public void Ctrl_n_starts_a_snip() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        var msg = new Message();
        Call(f, "ProcessCmdKey", msg, Keys.Control | Keys.N);
        Assert.Single(host.Snips);
    });

    [Fact]
    public void Mode_switch_changes_the_saved_mode() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        Click(f, Center(f, "mode.Window"));
        Assert.Equal(SnipMode.Window, host.Settings.Mode);
        Click(f, Center(f, "mode.FullScreen"));
        Assert.Equal(SnipMode.FullScreen, host.Settings.Mode);
        Assert.Equal(2, host.Changes);
    });

    [Fact]
    public void Closing_the_window_only_hides_it() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        f.Close();
        Pump();
        Assert.False(f.IsDisposed);
        f.AllowClose = true;
        f.Close();
        Assert.True(f.IsDisposed);
    });

    [Fact]
    public void Recent_snips_come_from_the_save_folder_newest_first() => Sta(() =>
    {
        var host = new FakeHost();
        Directory.CreateDirectory(host.Settings.SaveFolder);
        try
        {
            for (int i = 0; i < 3; i++)
            {
                using var pic = Picture(64 + i, 40);
                var p = Path.Combine(host.Settings.SaveFolder, $"shot{i}.png");
                pic.Save(p);
                File.SetLastWriteTime(p, DateTime.Now.AddMinutes(i - 10));
            }
            File.WriteAllText(Path.Combine(host.Settings.SaveFolder, "notes.txt"), "not a picture");

            using var f = Open(host);
            Load(f);
            Assert.Equal(new[] { "shot2.png", "shot1.png", "shot0.png" }, f.Recent.Select(r => Path.GetFileName(r.Path)));
            Assert.All(f.Recent, r => Assert.NotNull(r.Thumb));
            Assert.Equal(new Size(66, 40), f.Recent[0].Size);

            // The file isn't held open: it can be deleted while the window shows it.
            File.Delete(Path.Combine(host.Settings.SaveFolder, "shot2.png"));
        }
        finally { Directory.Delete(host.Settings.SaveFolder, true); }
    });

    [Fact]
    public void A_new_snip_appears_first_and_unsaved_ones_are_capped() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        using var pic = Picture(50, 30);
        for (int i = 0; i < 15; i++) f.AddSnip(pic, null);
        Assert.Equal(12, f.Recent.Count);
        Assert.All(f.Recent, r => Assert.Null(r.Path));
        Assert.NotNull(f.Recent[0].Full);
    });

    [Fact]
    public void Tile_buttons_show_on_hover_and_copy_works() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        using var pic = Picture(50, 30);
        f.AddSnip(pic, null);
        Assert.DoesNotContain("tile.0.copy", f.HitIds);
        Move(f, Center(f, "tile.0"));
        Assert.Contains("tile.0.copy", f.HitIds);
        Assert.DoesNotContain("tile.0.show", f.HitIds); // not saved, so nothing to show in a folder
        Click(f, Center(f, "tile.0.copy"));
        Assert.Equal("Copied to the clipboard.", f.Notice);
    });

    [Fact]
    public void Settings_page_toggles_and_goes_back() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host);
        Click(f, Center(f, "hdr.settings"));
        Assert.Equal(MainForm.Page.Settings, f.CurrentPage);

        bool before = host.Settings.AutoSave;
        Click(f, Center(f, "set.autosave"));
        Assert.Equal(!before, host.Settings.AutoSave);

        Click(f, Center(f, "set.tray"));
        Assert.True(host.Settings.ShowTrayIcon);

        Click(f, Center(f, "set.startup"));
        Assert.False(host.StartupOn);

        Click(f, Center(f, "set.shortcuts"));
        Assert.Equal(1, host.Shortcuts);

        Click(f, Center(f, "hdr.back"));
        Assert.Equal(MainForm.Page.Home, f.CurrentPage);
    });

    [Fact]
    public void Quit_is_reachable_even_in_a_small_window() => Sta(() =>
    {
        var host = new FakeHost();
        using var f = Open(host, 560, 520);
        f.ToSettings();
        // Scroll down until Quit is on screen, then click it.
        for (int i = 0; i < 20 && !f.ClientRectangle.Contains(Center(f, "set.quit")); i++)
            Call(f, "ScrollBy", 60);
        Click(f, Center(f, "set.quit"));
        Assert.Equal(1, host.Quits);
    });

    /// <summary>Not a check: writes screenshots of the window when SNIPPRO_SHOTS names a folder.</summary>
    [Fact]
    public void Screenshots() => Sta(() =>
    {
        var dir = Environment.GetEnvironmentVariable("SNIPPRO_SHOTS");
        if (string.IsNullOrEmpty(dir)) return;
        var host = new FakeHost();
        using var f = Open(host);
        void Shot(string name)
        {
            using var bmp = new Bitmap(f.ClientSize.Width, f.ClientSize.Height);
            using (var g = Graphics.FromImage(bmp)) f.PaintTo(g);
            bmp.Save(Path.Combine(dir, name));
        }
        Shot("home-empty.png");
        var samples = Directory.Exists(Path.Combine(dir, "samples")) ? Directory.GetFiles(Path.Combine(dir, "samples"), "*.png") : Array.Empty<string>();
        foreach (var s in samples) { using var b = new Bitmap(s); f.AddSnip(b, s); }
        Move(f, Center(f, "tile.1"));
        Shot("home.png");
        Move(f, Center(f, "snip"));
        Shot("home-hover.png");
        f.ToSettings();
        Move(f, Center(f, "set.markup"));
        Shot("settings.png");
    });
}
