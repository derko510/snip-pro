# Snip Pro

A fast, dependable replacement for the Windows Snipping Tool. Press **Win+Shift+S**, drag, done.

**Website:** [snip-pro.vercel.app](https://snip-pro.vercel.app) (try a snip in your browser) · **Download:** [SnipPro.exe](https://github.com/derko510/snip-pro/releases/latest/download/SnipPro.exe)

![Snip Pro demo: Win+Shift+S, drag a box, then mark it up](docs/demo.gif)

## Why I built it

I take a lot of screenshots, and Win+Shift+S kept failing on me. Sometimes nothing happened. Sometimes it just captured an error. When I looked at the Windows event log, the built-in Snipping Tool had crashed 22 times in three days, and every crash was a screenshot I didn't get.

So I built Snip Pro to do the same job without the flakiness. It's written in Rust: the whole app is a single 0.9 MB exe that uses about 3 MB of memory while it waits for the shortcut. It keeps running in the background, even with its window closed. Pressing the shortcut doesn't have to launch anything that can crash, and if Windows ever drops the shortcut, Snip Pro re-arms it on its own.

## What it does

- **A real app window.** Open Snip Pro to start a snip, switch modes, browse your recent snips (click one to mark it up, or copy it, or show it in its folder) and change settings. Closing the window keeps the shortcut working; quit from Settings.
- **Same shortcut.** Snip Pro takes over Win+Shift+S, so Windows' tool doesn't open. Print Screen can trigger it too if you turn that on.
- **Instant freeze.** The screen is captured the moment you press the shortcut, so menus and tooltips stay in the shot.
- **Modes.** Rectangle, Window and Full screen, picked from a small toolbar at the top of the screen.
- **Clipboard and file.** Every snip goes to the clipboard and is saved as a PNG in `Pictures\Screenshots`.
- **Markup editor.** Draw with pen, highlighter, arrows, rectangles and text, then erase, crop, undo and redo. You can select, move and resize marks, and zoom and pan.
- **Stays alive.** It starts at sign-in through Task Scheduler and comes back within a minute if it ever stops.
- **Works over admin windows** (optional). Turn on "Work over admin windows" in Settings so the shortcut works even when an admin window is in front.

## How it stays reliable

- A low-level keyboard hook catches Win+Shift+S before Windows does. It runs on its own thread, does no work inside the callback, and is re-installed every 10 seconds and after sleep or unlock. Windows silently removes hooks that stall, so this matters.
- Captures use GDI, which is fast and needs no GPU device kept in memory. On HDR monitors it switches to Windows.Graphics.Capture so colours come out right, and releases it again after a minute idle.
- Clipboard writes retry, because other apps sometimes hold the clipboard open.

## Install

Download `SnipPro.exe` from [Releases](../../releases) and run it. Snip Pro opens its window, adds itself to the Start menu and registers itself to start at sign-in. You can change that and everything else in Settings. A notification-area icon is available too if you want one (off by default).

If the release is unsigned, Windows SmartScreen may warn you the first time. Click **More info**, then **Run anyway**.

## Build

The website is in `web/` (static HTML/CSS/JS, deployed on Vercel). `tools/record_demo.py` records the demo video.


You need Rust (stable, MSVC toolchain).

```powershell
cd rust
$env:SNIPPRO_CHANNEL = "release"; cargo build --release   # the real app -> target\release\SnipPro.exe
cargo build --release                                      # dev build: separate settings, Ctrl+Alt+F9, won't touch an installed copy
cargo test
```

The original C# (.NET 8) version is still in the repo root and was released as v1.0.0.

## Stress test

`tools/stress.py` is a live A/B test against Windows' Snipping Tool. It presses Win+Shift+S, drags a 300×200 box and waits for the image on the clipboard, alternating the two tools in blocks of 10. It waits until you've left the PC idle for a minute, takes over the mouse and keyboard (about 9 minutes at the default 100 snips per tool; `RUNS=1000` takes about an hour), stops if you move the mouse, refuses to run while another screenshot tool is open, and checks Snip Pro's log after every snip to confirm which tool took it.

Latest run (Dec 15 2026, Windows 11, 2560×1440, **2,000 snips** over 56 minutes; raw data in [`tools/results`](tools/results)):

| | Snips that worked | Selection overlay appears (median / p95 / p99 / worst) | Snip on clipboard (median / p95 / worst) | Crashes |
| --- | --- | --- | --- | --- |
| Windows Snipping Tool | 999/1000 | 294 / 330 / 450 / 1016 ms | 672 / 732 / 1394 ms | 0 |
| **Snip Pro 1.1.1** | **1000/1000** | **72 / 90 / 112 / 166 ms** | **394 / 423 / 591 ms** | 0 |

Windows' one miss: its overlay opened, but no image reached the clipboard within 5 seconds. Snip Pro's selection overlay is about 4× faster to appear, its slowest one (166 ms) was quicker than Windows' typical one (294 ms), and snips typically reached the clipboard about 280 ms sooner. Neither tool crashed, so this shows speed and consistency more than crash-resistance: the Snipping Tool crashes that started this project (22 in three days) didn't happen once in these 1,000 snips.

## Shortcuts

| Where | Keys |
| --- | --- |
| Anywhere | **Win+Shift+S** starts a snip |
| Snip Pro window | **Ctrl+N** new snip. **Esc** leaves Settings |
| While snipping | **Esc** or right-click cancels |
| Markup | **V** select, **P** pen, **H** highlighter, **A** arrow, **R** rectangle, **T** text, **E** eraser, **C** crop |
| Markup | **1–6** pick a colour. **Ctrl+Z / Ctrl+Y** undo and redo. **Ctrl+C** copy. **Ctrl+S** save |
| Markup | **Ctrl+wheel** zoom. **Ctrl+0** fit. **Ctrl+1** 100%. **Space+drag** pan |
