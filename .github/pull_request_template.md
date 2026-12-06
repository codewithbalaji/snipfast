## Why

What problem does this solve, and why does it belong in SnipFast (offline, small, fast)?

## What changed

Describe the change. Link the issue, if there is one.

## Verification

List the commands and desktops you actually tested (distribution, GNOME or KDE or other, Wayland or X11). Write "not verified" for what you could not test. For UI changes add before and after screenshots with fake content only, in light and dark themes when colours or layout change.

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] `cargo test --locked` (or the specific tests for the code I changed)
- [ ] `cargo deny check` passes, and I added no network, telemetry or analytics crate
- [ ] Screenshots, recordings and test fixtures contain fake content only (no real documents, chats, names, tokens)
- [ ] I added or updated tests for behaviour that can regress
- [ ] I updated the README and `CHANGELOG.md` (`[Unreleased]`) for user-visible changes
- [ ] This pull request is one concern, and I understand every line, including AI-assisted code
