namespace SnipPro;

internal enum HotkeyAction { Snip, SnipWindow, SnipFullScreen, MarkUpLast }

/// <summary>A key plus modifiers, e.g. Win+Shift+S. Stored in settings as that text.</summary>
internal readonly record struct Hotkey(bool Win, bool Ctrl, bool Alt, bool Shift, int Vk)
{
    public bool HasModifier => Win || Ctrl || Alt || Shift;

    /// <summary>Keys that are fine to use alone because they don't type anything.</summary>
    public bool SafeAlone => Vk is 0x2C /*PrtSc*/ or 0x13 /*Pause*/ or 0x91 /*ScrollLock*/ or 0x2D /*Insert*/
                             or (>= 0x70 and <= 0x87) /*F1-F24*/;

    public override string ToString()
    {
        var parts = new List<string>();
        if (Win) parts.Add("Win");
        if (Ctrl) parts.Add("Ctrl");
        if (Alt) parts.Add("Alt");
        if (Shift) parts.Add("Shift");
        parts.Add(KeyName(Vk));
        return string.Join("+", parts);
    }

    public static Hotkey? Parse(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        bool win = false, ctrl = false, alt = false, shift = false;
        int vk = 0;
        foreach (var raw in text.Split('+', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            switch (raw.ToLowerInvariant())
            {
                case "win": win = true; break;
                case "ctrl": case "control": ctrl = true; break;
                case "alt": alt = true; break;
                case "shift": shift = true; break;
                default: vk = VkFromName(raw); break;
            }
        }
        return vk == 0 ? null : new Hotkey(win, ctrl, alt, shift, vk);
    }

    public static string KeyName(int vk) => vk switch
    {
        0x2C => "Print Screen",
        0x13 => "Pause",
        0x91 => "Scroll Lock",
        0x2D => "Insert",
        0x2E => "Delete",
        0x24 => "Home",
        0x23 => "End",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x20 => "Space",
        0x0D => "Enter",
        0x09 => "Tab",
        0x08 => "Backspace",
        0x1B => "Esc",
        0x25 => "Left", 0x26 => "Up", 0x27 => "Right", 0x28 => "Down",
        >= 0x30 and <= 0x39 => ((char)vk).ToString(),
        >= 0x41 and <= 0x5A => ((char)vk).ToString(),
        >= 0x60 and <= 0x69 => "Num " + (vk - 0x60),
        >= 0x70 and <= 0x87 => "F" + (vk - 0x6F),
        0xBA => ";", 0xBB => "=", 0xBC => ",", 0xBD => "-", 0xBE => ".", 0xBF => "/", 0xC0 => "`",
        0xDB => "[", 0xDC => "\\", 0xDD => "]", 0xDE => "'",
        _ => ((Keys)vk).ToString(),
    };

    private static int VkFromName(string name)
    {
        for (int vk = 1; vk < 0xFF; vk++)
            if (string.Equals(KeyName(vk), name, StringComparison.OrdinalIgnoreCase)) return vk;
        return 0;
    }

    public static bool IsModifierVk(int vk) =>
        vk is 0x10 or 0x11 or 0x12 or 0xA0 or 0xA1 or 0xA2 or 0xA3 or 0xA4 or 0xA5 or 0x5B or 0x5C;
}
