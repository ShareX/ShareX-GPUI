# Changelog

All notable user-facing changes to ShareX GPUI are documented here. Each release section is embedded directly into its GitHub Release description alongside the SHA-256 checksums.

## [ShareX 0.5.0](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.0) - 2026-12-26 {#v0.5.0}

### Highlights

- **Video Editor, Trimmer & Player:** Added a full Video Editor powered by in-process FFmpeg libraries, complete with timeline previews, trim-to-playhead editing, click zooms, recorded cursor rendering, click sounds, text, shapes, transitions, effects, color adjustments, and unified Video Trimmer and Video Player windows marked as new in the Tools menu (plus fullscreen toggle on double click and roughly 200 MB lower memory usage).
- **Audio Editor & audio-only recording:** Added the Audio Editor with multitrack waveforms, microphone and system audio recording (including audio-only recording without video), editing, export, and non-destructive live-preview speed, pitch, and noise-reduction effects.
- **Color Picker redesign:** Redesigned the Color Picker to match the editor look, adding a shades strip, HSL harmony strip, and a dedicated values panel.
- **Vivid icons, icon pack tiles & Tools grid:** Added the multicolor Vivid icon pack covering the sidebar, tools, and settings, added icon pack preview tiles on the Theme settings page, and reorganized the Tools grid into four columns with category labels and names on the left.
- **Monitor targeting & destination picking:** Added specific-monitor capture hotkeys with monitor selection from the hotkey task menu, and added the option to start an upload with a chosen destination.
- **Image Editor & Photo Editor:** Added the compact toolbar option for the Image Editor, drag-out ruler guides, an editable zoom percentage in the status bar, drag-and-drop file placement or opening in the Photo Editor, and rename/delete controls for snapshots in the History panel.
- **Linux & Wayland robustness:** Added KDE Plasma and Sway window listing for region snapping, KDE Wayland active window capture, persistent per-monitor Wayland portal screencast tokens, live desktop health probes in `sharex --diagnose`, and declared the `libEGL` dependency in `.deb` and `.rpm` packages.
- **Updater, uploaders & fixes:** Switched update verification to GitHub API release digests, prepared updater support for dual Windows release asset names, added full XPath 1.0 support for custom uploaders, added clear GitHub request-limit messages with retry, reviewed translations across all languages, froze the screen while the Screen Color Picker is open so moving content does not shift picked colors, and fixed the stuck capture cursor and short hotkey presses.

## [ShareX 0.4.1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.4.1) - 2026-12-20 {#v0.4.1}

> **ShareX GPUI has moved here from `ShareX/ShareX-Canary`.**
>
> This is the first ShareX GPUI release published at **https://github.com/ShareX/ShareX-GPUI/releases** (mirrored one final time at [ShareX/ShareX-Canary v0.4.1](https://github.com/ShareX/ShareX-Canary/releases/tag/v0.4.1) as a bridging release). All future GPUI releases will be published only in this repository.

### Highlights since v0.4.0

- **Updater moved to `ShareX/ShareX-GPUI`:** Automatic update checks and release manifests now point to `ShareX/ShareX-GPUI` (`seq 10`), and no longer require an Ed25519 manifest signature (relying on OS code signing on Windows/macOS and package managers on Linux).
- **Ask before downloading:** The update dialog now asks before downloading an update, and skips update checks when automatic update checks are disabled.
- **Photo Editor & Image Editor:** Added gradient dithering in the Photo Editor, improved preview/thumbnail and image-effect decoding performance, fixed Quick Mask and locked-guide handling, and completed localization across editor dialogs and tooltips.
- **Recording, History & Uploaders:** Fixed FFmpeg `ddagrab` monitor selection, stalled `parec` audio capture, overwrite handling, History date filtering, OneDrive upload ranges, Plik filename encoding, and custom uploader Export All collisions.
