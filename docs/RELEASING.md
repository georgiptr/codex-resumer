# Building and releasing CodexResumer

CodexResumer targets Windows 11 x64. The source and release archives are MIT
licensed.

## Build and package

1. Install rustup for Windows MSVC and the Visual C++ build tools/Windows SDK.
   `rust-toolchain.toml` pins the Rust version with rustfmt, Clippy and
   llvm-tools; CI installs the same toolchain. Install the coverage tool with
   `cargo install cargo-llvm-cov --locked`.
2. Run `powershell -NoProfile -File scripts/check.ps1` (`-Offline` for cached
   crates). It checks formatting, runs Clippy with warnings as errors, runs the
   tests under coverage and fails below 95% line coverage of the core
   (`cli.rs`, `domain.rs`, `engine.rs`, `storage.rs`). Adapter coverage is
   reported separately. No test needs a desktop session, so CI runs the same
   check.
3. Run `pwsh -NoProfile -File scripts/package.ps1` (PowerShell 7, which
   writes portable ZIP paths). It builds the release
   executable with `scripts/build-release.ps1`, collects the license texts of
   linked crates from Cargo.lock and writes
   `dist/CodexResumer-X.Y.Z-windows-x64-portable.zip` containing
   `CodexResumer-X.Y.Z/` with `codexresumer.exe`, `LICENSE`, `README.md` and
   `THIRD_PARTY_LICENSES.txt`. Packaging never launches the app.

`scripts/build-release.ps1` builds for runtime speed (`opt-level = 3`, fat LTO,
one codegen unit, stripped), keeps the static CRT and the x86-64-v2 CPU baseline
that Windows 11 24H2 requires, and remaps source, profile and dependency-cache
paths so binaries do not reveal the build machine. Environment `RUSTFLAGS`
replace `.cargo/config.toml`, so any script that sets them repeats those flags.

## Versioning

Versions are semver, with Cargo.toml as the single source; `--version`, the tray
tooltip, window titles and the executable's version resource all follow it.
Bump only when releasing: patch for fixes, minor for features, major for breaking
settings or journal changes. Update Cargo.toml and Cargo.lock together.

## Releasing

1. Review the changes since the previous release tag and choose the version.
2. Optionally move `rust-toolchain.toml` to the newest stable Rust, then run the
   full check and packaging locally.
3. Squash all work since the previous release into a single commit titled
   exactly `Release vX.Y.Z` with no body, and tag it
   `git tag -a vX.Y.Z -m "CodexResumer X.Y.Z"`.
4. Push `main`, then the tag. The `Build draft release` workflow runs the check,
   packages the ZIP and creates a draft release titled `CodexResumer X.Y.Z`. It
   fails if the tag and the Cargo version differ.
5. Download the draft's asset into an empty folder, compare its SHA-256 with the
   digest GitHub reports, list the ZIP contents and run only
   `codexresumer.exe --version` from the extracted copy.
6. Write the release notes, then publish the draft.

## Release notes style

Write for users: a heading `## What's new in CodexResumer X.Y.Z` and a few
bullets, one per change people will notice, each a **bold summary.** followed by
one sentence. Leave out internal changes, build settings, tests, verification
results, download instructions and checksums.
