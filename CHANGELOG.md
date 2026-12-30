# Changelog

All notable user-facing changes to ShareX GPUI are documented here. Each release section is embedded directly into its GitHub Release description alongside the SHA-256 checksums.

## [ShareX 0.6.0](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.6.0) - 2026-12-29

### Highlights

- **Built-in screen recorder:** Screen recording now always uses the built-in recorder. The old FFmpeg recording options window, custom FFmpeg recording settings, and two-pass recording were removed. The recorder settings now have separate "Capture" and "Encoding" panels.
- **Recording encoders:** Added H.264 and H.265 encoder choices on Windows (listed by format and encoder) and H.264 hardware encoding on Linux through VA-API. On Windows, "Automatic" tries hardware encoders before falling back to software, tries Media Foundation before Quick Sync on Intel graphics, keeps NVIDIA and AMD frames on the graphics card when capturing on the same GPU, and converts frames on the GPU before copying to main memory. On Mac, 5K and 6K displays can now record using HEVC.
- **GIF recording & tools:** GIF screen recordings, the Animated GIF Maker, and the Animated GIF Trimmer now encode with [gifski](https://gif.ski/) for per-frame color palettes and skip unchanged frames during recording.
- **OCR languages:** Added Cyrillic and Korean recognition with models you can download when needed. Use "Retry scan in" to read the image again in a selected language. Latin, Chinese, and Japanese remain available offline with the standard installation.
- **Video tools:** The Video Converter, Video Trimmer, and Video Thumbnailer now use the included FFmpeg libraries directly. The converter also supports transparent GIFs and GIFs with odd dimensions as input for video conversion.
- **Display capture:** Added support for capturing and recording from more 10-bit displays on Linux. Improved color handling in Mac screenshots and applied HDR screenshot color correction to scrolling captures.
- **Image Editor & Region Capture:** On Windows, use the arrow keys to move the pointer by one pixel when no annotation is selected or while dragging an annotation. Hold <kbd>Shift</kbd> to move by ten pixels. <a class="badge" href="https://github.com/CubityFirst"><i class="fa-brands fa-github"></i>CubityFirst</a>
- **Theme & task list:** Made Vivid the default icon pack and enabled full-width scroll bars by default. Added theme tiles and accent color swatches to Theme settings. Turn off "Show the most recent task first" to put new tasks at the end of the list.
- **Notifications & hotkeys:** Added a "Copy file path" button to notifications with action buttons when the saved file is available. Hotkey settings now explain why a shortcut could not be registered.
- **Keyboard, accessibility & History:** Made more editor controls, color swatches, and history items available to screen readers. Added Up/Down and scroll-wheel stepping for number boxes, Page Up/Page Down scrolling for focused lists and pages, keyboard context-menu support in History, and kept the History window responsive while deleting files.

## [ShareX 0.5.0](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.0) - 2026-12-26

### Highlights

- **Video Editor, Trimmer & Player:** Added a full Video Editor powered by in-process FFmpeg libraries, complete with timeline previews, trim-to-playhead editing, click zooms, recorded cursor rendering, click sounds, text, shapes, transitions, effects, color adjustments, and unified Video Trimmer and Video Player windows marked as new in the Tools menu (plus fullscreen toggle on double click and roughly 200 MB lower memory usage).
- **Audio Editor & audio-only recording:** Added the Audio Editor with multitrack waveforms, microphone and system audio recording (including audio-only recording without video), editing, export, and non-destructive live-preview speed, pitch, and noise-reduction effects.
- **Color Picker redesign:** Redesigned the Color Picker to match the editor look, adding a shades strip, HSL harmony strip, and a dedicated values panel.
- **Vivid icons, icon pack tiles & Tools grid:** Added the multicolor Vivid icon pack covering the sidebar, tools, and settings, added icon pack preview tiles on the Theme settings page, and reorganized the Tools grid into four columns with category labels and names on the left.
- **Monitor targeting & destination picking:** Added specific-monitor capture hotkeys with monitor selection from the hotkey task menu, and added the option to start an upload with a chosen destination.
- **Image Editor & Photo Editor:** Added the compact toolbar option for the Image Editor, drag-out ruler guides, an editable zoom percentage in the status bar, drag-and-drop file placement or opening in the Photo Editor, and rename/delete controls for snapshots in the History panel.
- **Linux & Wayland robustness:** Added KDE Plasma and Sway window listing for region snapping, KDE Wayland active window capture, persistent per-monitor Wayland portal screencast tokens, live desktop health probes in `sharex --diagnose`, and declared the `libEGL` dependency in `.deb` and `.rpm` packages.
- **Updater, uploaders & fixes:** Switched update verification to GitHub API release digests, prepared updater support for dual Windows release asset names, added full XPath 1.0 support for custom uploaders, added clear GitHub request-limit messages with retry, reviewed translations across all languages, froze the screen while the Screen Color Picker is open so moving content does not shift picked colors, and fixed the stuck capture cursor and short hotkey presses.

## [ShareX 0.4.1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.4.1) - 2026-12-20

> **ShareX GPUI has moved here from `ShareX/ShareX-Canary`.**
>
> This is the first ShareX GPUI release published at **https://github.com/ShareX/ShareX-GPUI/releases** (mirrored one final time at [ShareX/ShareX-Canary v0.4.1](https://github.com/ShareX/ShareX-Canary/releases/tag/v0.4.1) as a bridging release). All future GPUI releases will be published only in this repository.

### Highlights since v0.4.0

- **Updater moved to `ShareX/ShareX-GPUI`:** Automatic update checks and release manifests now point to `ShareX/ShareX-GPUI` (`seq 10`), and no longer require an Ed25519 manifest signature (relying on OS code signing on Windows/macOS and package managers on Linux).
- **Ask before downloading:** The update dialog now asks before downloading an update, and skips update checks when automatic update checks are disabled.
- **Photo Editor & Image Editor:** Added gradient dithering in the Photo Editor, improved preview/thumbnail and image-effect decoding performance, fixed Quick Mask and locked-guide handling, and completed localization across editor dialogs and tooltips.
- **Recording, History & Uploaders:** Fixed FFmpeg `ddagrab` monitor selection, stalled `parec` audio capture, overwrite handling, History date filtering, OneDrive upload ranges, Plik filename encoding, and custom uploader Export All collisions.
