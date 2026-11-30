# CodexResumer

Explain decisions clearly and discuss high-level product changes with the maintainer.

Small portable Rust/Win32 tray utility for Windows x64. Explicitly select and arm
one open Codex chat. Monitor until cancelled, send `continue` once after its reset
plus grace, then return to unarmed. Every launch starts unarmed. No Windows
startup registration, service, telemetry or web engine.

The icon is `<C>`: gray unarmed, green monitoring, yellow waiting for reset and
during submission. Errors and results are explained in text.

Automation is confined to the selected window, process creation time, named UIA
document and runtime identity. Do not guess another target, overwrite a draft,
scan history as if it were a current warning, or retry an uncertain send. Flush
submission intent before editing. Use UIA Invoke on a unique Send button, never
global input, mouse coordinates or clipboard.

Use `--development --details` for UI work: synthetic automation and isolated files
in `development` beside the executable. Do not arm or submit to real chats as a
routine test. `--probe --output PATH` is read-only and omits drafts/conversation
text. Report live sending and locked-session acceptance limits accurately.

Read `AGENTS.local.md` too when it exists: it holds this machine's private rules
(deployment folder and deploy command) and is ignored by Git.

Run `powershell -NoProfile -File scripts/check.ps1` (`-Offline` with cached
crates): format, strict Clippy, tests and at least 95% line coverage of the core
(`cli.rs`, `domain.rs`, `engine.rs`, `storage.rs`). Test bodies live in
`src/tests/` and are excluded; `automation.rs`, `ui.rs` and `main.rs` are adapters,
reported separately. Inspect actual dialog rendering at normal and high DPI. Keep
private runtime files and screenshots out of commits.

Versions are semver from Cargo.toml (`--version`, tooltip and titles show
`CodexResumer X.Y.Z`). Bump only when releasing: patch for fixes, minor for
features, major for breaking settings/journal changes. Local deploys between
releases keep the current version. Rust is pinned in `rust-toolchain.toml`; release
builds use `scripts/build-release.ps1` (speed profile, static CRT, x86-64-v2, local
paths remapped). Anything that sets RUSTFLAGS must repeat those flags.

Released on GitHub as `georgiptr/codex-resumer`: a portable ZIP built by the tag
workflow, following [docs/RELEASING.md](docs/RELEASING.md). Commit directly on
`main`. GitHub receives only one squashed `Release vX.Y.Z` commit per release;
nothing is pushed between releases, and nothing is pushed or published without an
explicit request. Tracked files, commits and binaries must not contain machine
paths, private tool names or details of the maintainer's environment.
