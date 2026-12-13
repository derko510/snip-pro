using System.Reflection;
using System.Runtime.InteropServices;

namespace SnipPro.Tests;

/// <summary>
/// Headless helpers. Windows are created but never shown, and input is delivered straight to a
/// window with SendMessage, so tests never move the real mouse, type on the real keyboard, or put
/// anything on screen.
/// </summary>
internal static class Headless
{
    /// <summary>Run on an STA thread with a WinForms sync context (what WinForms windows need).</summary>
    public static void Sta(Action body)
    {
        Exception? error = null;
        var t = new Thread(() =>
        {
            SynchronizationContext.SetSynchronizationContext(new WindowsFormsSynchronizationContext());
            try { body(); }
            catch (Exception ex) { error = ex; }
        });
        t.SetApartmentState(ApartmentState.STA);
        t.Start();
        if (!t.Join(TimeSpan.FromSeconds(60))) throw new TimeoutException("STA test timed out");
        if (error != null) throw new Exception("Test failed on STA thread", error);
    }

    [DllImport("user32.dll")] private static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr h, int msg, IntPtr w, IntPtr l);

    private const int WM_MOUSEMOVE = 0x200, WM_LBUTTONDOWN = 0x201, WM_LBUTTONUP = 0x202, WM_RBUTTONDOWN = 0x204, WM_RBUTTONUP = 0x205;
    private const int WM_KEYDOWN = 0x100, WM_KEYUP = 0x101, WM_CHAR = 0x102;
    private const int MK_LBUTTON = 1, MK_CONTROL = 8;

    private static IntPtr XY(Point p) => (IntPtr)((p.Y << 16) | (p.X & 0xFFFF));

    public static void Move(Control c, Point p, bool leftDown = false) =>
        SendMessage(c.Handle, WM_MOUSEMOVE, (IntPtr)(leftDown ? MK_LBUTTON : 0), XY(p));

    public static void Click(Control c, Point p)
    {
        Move(c, p);
        SendMessage(c.Handle, WM_LBUTTONDOWN, (IntPtr)MK_LBUTTON, XY(p));
        SendMessage(c.Handle, WM_LBUTTONUP, IntPtr.Zero, XY(p));
        Pump();
    }

    public static void RightClick(Control c, Point p)
    {
        var h = c.Handle;
        SendMessage(h, WM_RBUTTONDOWN, (IntPtr)2, XY(p));
        SendMessage(h, WM_RBUTTONUP, IntPtr.Zero, XY(p)); // the window may have closed itself already
        Pump();
    }

    public static void Drag(Control c, Point from, Point to, int steps = 3)
    {
        Move(c, from);
        SendMessage(c.Handle, WM_LBUTTONDOWN, (IntPtr)MK_LBUTTON, XY(from));
        for (int i = 1; i <= steps; i++)
        {
            var p = new Point(from.X + (to.X - from.X) * i / steps, from.Y + (to.Y - from.Y) * i / steps);
            Move(c, p, leftDown: true);
        }
        if (!c.IsDisposed) SendMessage(c.Handle, WM_LBUTTONUP, IntPtr.Zero, XY(to));
        Pump();
    }

    /// <summary>Post a key to the window and pump, so it goes through ProcessCmdKey like real typing.</summary>
    public static void Key(Control c, Keys key, bool ctrl = false)
    {
        // Ctrl state for ProcessCmdKey comes from Control.ModifierKeys, which reads the real keyboard.
        // So Ctrl shortcuts are invoked through the form's own command method instead (see Editor tests).
        PostMessage(c.Handle, WM_KEYDOWN, (IntPtr)(int)key, IntPtr.Zero);
        PostMessage(c.Handle, WM_KEYUP, (IntPtr)(int)key, (IntPtr)unchecked((int)0xC0000001));
        Pump();
    }

    public static void Type(Control c, string text)
    {
        foreach (var ch in text) PostMessage(c.Handle, WM_CHAR, (IntPtr)ch, IntPtr.Zero);
        Pump();
    }

    public static void Pump()
    {
        for (int i = 0; i < 5; i++) { Application.DoEvents(); Thread.Sleep(5); }
    }

    public static T Field<T>(object o, string name) =>
        (T)o.GetType().GetField(name, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!.GetValue(o)!;

    public static object? Call(object o, string name, params object?[] args) =>
        o.GetType().GetMethod(name, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!.Invoke(o, args);

    /// <summary>A recognisable test picture: a colour gradient with a grid, no flat areas.</summary>
    public static Bitmap Picture(int w, int h)
    {
        var bmp = new Bitmap(w, h, System.Drawing.Imaging.PixelFormat.Format32bppPArgb);
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
                bmp.SetPixel(x, y, Color.FromArgb(255, (x * 7) % 256, (y * 5) % 256, ((x + y) * 3) % 256));
        return bmp;
    }
}

/// <summary>Runs posted callbacks immediately, so hook events can be asserted synchronously.</summary>
internal sealed class InlineContext : SynchronizationContext
{
    public override void Post(SendOrPostCallback d, object? state) => d(state);
    public override void Send(SendOrPostCallback d, object? state) => d(state);
}
