# benchmarking

How we measure the Rust port against its two yardsticks: the Avalonia ShareX (does it look and behave the same) and
the clock (is it fast). Neither is judged by opinion.

| Folder | Measures | Status |
|---|---|---|
| [`parity/`](parity) | Visual parity with the Avalonia ShareX: compares two screenshots of the same screen and reports where and how much they differ | `compare`, `align` and `batch` work, with tests |
| `startup/` (planned) | Hotkey to first overlay frame and cold start, with hyperfine (planning repo: `research/benchmarking-method.md`, R003 §7) | not started |

## parity

`parity compare reference.png port.png out/` writes a side-by-side image, a diff and a 50/50 overlay, and prints the
differing pixels and the boxes around them in the reference's own coordinates. A screen is "visually
identical" when the remaining differences are only text antialiasing of identical shapes. It has no window and no
platform code, so it runs on every platform and in CI.

To check many screens at once, keep the screenshots in two folders with the same file names and run `batch`:

```sh
parity batch reference/ port/ out/ --align-rows        # add --crop-border for Windows captures
```

`batch` pairs `reference/<screen>.png` with `port/<screen>.png` (subfolders too). For each screen that differs it
writes `out/<screen>/compare.png` (reference | port | difference, under blue, green and magenta bars) and up to three
`focus-N.png` crops of the largest changed areas, doubled when small. `out/report.md` lists every screen: identical,
differs (percent and areas), or missing on one side. `--align-rows` first matches rows that only moved up or down, so a
toolbar 3 pixels taller shows as the toolbar alone and the rest is noted as "rows only moved" (an orange edge in the
difference panel), not as a changed window. It needs both screenshots at the same width.

Taking the screenshots at the same window size and scaling is still done by hand. Planned:

- a `capture` step per platform (Windows API, `grim` on Wayland, X11 and macOS tools) so a screen is shot the same way
  every time;
- a headless "render this screen to a PNG" mode in the app, so a screen can be compared in CI without a display;
- a folder of reference screenshots of the Avalonia ShareX, compared with `batch`.

The outputs follow the idea of the comparison scripts in CubityFirst's `sharexrs` repository. The code is our own.
`batch` and `--align-rows` borrow their design from [imuratalpay/ui-diff](https://github.com/imuratalpay/ui-diff)
(MIT, © 2026 Murat Alpay), which does the same for web pages; the row alignment in `src/rows.rs` is a translation of its
`alignRows` and carries its licence notice.
