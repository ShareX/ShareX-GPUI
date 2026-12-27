# FFmpeg bindings

`src/bindings.rs` holds the types, constants and functions of FFmpeg's libraries that ShareX uses. It is committed, so
building ShareX needs neither LLVM nor FFmpeg's headers. The build script (`build.rs`) puts the matching libraries next to
the executables.

Struct layouts only change with a library's major version. For a new major version, run [bindgen](https://github.com/rust-lang/rust-bindgen)
on the new headers with the allow list below, move the functions into the `functions!` block at the end of the file (grouped
by library, with the library's file name), and update the versions in `build.rs`, `src/load.rs` (two lists),
`crates/sharex/build.rs` (`/DELAYLOAD`), `packaging/windows/package-windows.ps1`, `packaging/linux/install-linux.sh` and
`.github/workflows/release.yml` (the last two also name `avdevice`).

- Headers: `libavformat/avformat.h`, `libavcodec/avcodec.h`, `libavfilter/{avfilter,buffersrc,buffersink}.h`,
  `libswresample/swresample.h`, `libswscale/swscale.h`, `libavutil/{avutil,channel_layout,display,hwcontext,opt,pixdesc}.h`
- Options: `--no-layout-tests --no-doc-comments --use-core --default-enum-style consts --no-prepend-enum-name`
- Functions: the ones in the `functions!` block
