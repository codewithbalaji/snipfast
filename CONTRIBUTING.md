# Contributing to SnipFast

Thanks for helping. SnipFast is a small, offline screenshot, annotation, OCR and screen-recording app for Linux (Wayland and X11), written in Rust with egui, with early Windows support (Windows 10 version 1703 or later, or Windows 11, x64; OCR is Linux only for now; recording on Windows has sound that is not yet checked on real hardware). Please read the product boundaries first: they decide what gets merged.

## Product boundaries

- **Offline.** No network code, no telemetry, no update checks, no cloud upload, no "share" features. A pull request that adds an HTTP, TLS, analytics or crash-reporting crate will be closed. `cargo deny check` and the review look for this.
- **Small and fast.** One binary, a few seconds from key press to the overlay. Say what a new dependency costs in binary size and start time, and ask before you add one. Prefer the standard library and crates already in `Cargo.lock`.
- **Private by default.** No history, no logs of content, no state files beyond what `SECURITY.md` lists. Helper programs (tesseract, GStreamer) run as hardened child processes and are never linked or bundled.
- **Our own design.** Don't copy another product's name, strings, icons or artwork.

If you are unsure whether an idea fits, open a feature request first.

## Build, run and test

Rust stable with edition 2024 support (1.85 or newer). No system `-dev` packages are needed to compile: Wayland, xkbcommon and OpenGL are loaded at run time.

```
cargo build --release
./target/release/snipfast                          # main window
./target/release/snipfast --capture                # rectangle snip
./target/release/snipfast --capture --mode window  # window | free | full | video
./target/release/snipfast --daemon                 # tray icon and global hotkey
```

On Windows a debug build's daemon shares the console it was started from (Ctrl+C there ends it). On Windows the main window starts a daemon from the same exe; choose Quit in its tray menu before rebuilding (Windows locks a running exe).

Optional runtime tools (not needed to build or to run the unit tests): `tesseract-ocr` for the Text tool, and `gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly` for recording. Tests that need them, a display or a session bus print `skipped: ...` and pass when they are missing.

## Checks before you open a pull request

CI runs the same commands:

```
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
```

`cargo deny` needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) (`cargo install cargo-deny --locked`). Run `cargo test` for the code you changed at least; add a test for behaviour that can regress. If you touched Windows-only code, also run `cargo check --target x86_64-pc-windows-msvc` (after `rustup target add x86_64-pc-windows-msvc`) or rely on the Windows CI job.

`scripts/ui-shots.sh` renders the UI in a private Xephyr and Openbox session for visual checks (needs Xephyr, openbox, dbus-run-session and ffmpeg; development only).

## Screenshots, recordings and test data

Use **fake content only**: in issues, pull requests, README images, test fixtures and bug reports. Never attach a screenshot or recording that shows real documents, chats, tokens, passwords, names or addresses. Crop or redact first, and remember that SnipFast's own annotations do not redact (crop instead). Test images are generated or made of invented text (see `tests/fixtures/`).

Do not commit large media. Screenshots for the README come from `scripts/ui-shots.sh` or a demo session.

## Commits and pull requests

- Small commits with [Conventional Commits](https://www.conventionalcommits.org/) messages: `feat(record): ...`, `fix(overlay): ...`, `docs: ...`, `ci: ...`, `test(ocr): ...`, `refactor(...)`, `perf(...)`, `chore(...)`.
- One concern per pull request. Fill in the pull request template, and list the commands and desktops you really tested (distribution, GNOME or KDE or other, Wayland or X11). Write "not verified" for what you could not test.
- Update `CHANGELOG.md` (the `[Unreleased]` section) and the README for user-visible changes.
- Be ready to explain every line you submit, including AI-assisted code.
- By contributing you agree that your work is licensed under the MIT licence (see `LICENSE`). New dependencies must fit the licence list in `deny.toml` and be added to `THIRD-PARTY-NOTICES.md` when they are bundled assets.

## Releases (maintainer)

Push a tag `vX.Y.Z` that matches the version in `Cargo.toml`. The release workflow builds the Linux tarball and `.deb`, the Windows x86_64 `.zip` (early support, unsigned), `SHA256SUMS` and build-provenance attestations, and uploads them to a **draft** GitHub release. Review the draft and publish it by hand.

Before tagging, build the Windows exe on a Windows machine the way the workflow does (`$env:RUSTFLAGS='-C target-feature=+crt-static -C link-arg=/DEPENDENTLOADFLAG:0x800'`, then `cargo build --release --locked --target x86_64-pc-windows-msvc`, then clear `RUSTFLAGS`) and run it by hand: start it from Explorer (no console window), take a snip, copy and paste, and run `--version` in a terminal. CI cannot start a GUI, and the release-only GUI subsystem is not built by the CI test job.

TODO: an AppImage and a Flatpak. Flatpak needs tesseract and the video encoder bundled first, and its sandbox rules for the portals checked. These are not done, so no workflow exists for them.

## Conduct and security

Be kind: see `CODE_OF_CONDUCT.md`. Report vulnerabilities privately as described in `SECURITY.md`.
