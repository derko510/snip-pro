// Stress-test numbers shown in the Benchmark section of index.html.
// Overwrite this file to update the page. Times are in milliseconds.
// ok = snips that landed on the clipboard (out of runsPerTool).
// Source: tools/results/2026-12-15-windows-vs-snippro-1000.json (tools/stress.py, RUNS=1000).
window.SNIP_RESULTS = {
  date: "2026-12-15",
  runsPerTool: 1000,
  windows: { ok: 999, overlayP50: 294, overlayP95: 330, overlayMax: 1016, clipP50: 672, clipP95: 732, crashes: 0 },
  snippro: { ok: 1000, overlayP50: 72, overlayP95: 90, overlayMax: 166, clipP50: 394, clipP95: 423, crashes: 0 },
  note: "Windows 11, one 2560 × 1440 monitor. 2,000 snips over 56 minutes, the two tools alternating in blocks of 10. Windows' one miss: the overlay opened but no image reached the clipboard within 5 seconds."
};
