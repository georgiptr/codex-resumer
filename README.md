# CodexResumer

A small portable Windows tray app that resumes one Codex desktop chat after its
usage limit resets. You explicitly select and arm an open chat. The app watches
that chat for a supported usage-limit warning, waits until the displayed reset
time plus a short grace period, submits `continue` once, and returns to unarmed.

> CodexResumer is an independent project. It is not affiliated with, endorsed by
> or supported by OpenAI. It works only through Windows UI Automation on the
> chat window you select, and a change to the Codex app's interface can stop it
> from detecting warnings until it is updated. It never uses Codex accounts,
> APIs, network endpoints or private data files.

## Requirements and download

- Windows 11 x64.
- The Codex desktop app.

Download `CodexResumer-X.Y.Z-windows-x64-portable.zip` from the
[latest release](https://github.com/georgiptr/codex-resumer/releases/latest),
extract it to a folder you can write to and run `codexresumer.exe`. There is no
installer. The executable is not code-signed, so Windows SmartScreen may ask you
to confirm the first launch.

## Use

1. Start `codexresumer.exe`. A `<C>` icon appears in the notification area.
2. Open the intended chat in Codex.
3. Left- or right-click the `<C>` tray icon and choose **Select chat and arm…**.
4. Select its named chat window, then choose **Arm selected chat**.
5. Use **Details…** for the status, reset time, planned resume and last result.

**Gray** = unarmed. **Green** = monitoring. **Yellow** = waiting for the reset or
submitting. **Cancel monitoring** disarms it. **Check now** inspects immediately
without bypassing the reset time. **Exit** closes the app.

Start and exit the app yourself; it does not start with Windows. Every launch
starts unarmed, and pending monitoring is never restored after a restart. After
a successful or uncertain submission, select and arm the chat again for another
run.

## Files beside the executable

The app keeps its files next to `codexresumer.exe`, not in the current working
directory or your user profile. Treat them as private.

| File | Purpose |
| --- | --- |
| `codexresumer.toml` | Settings, created with defaults on first launch |
| `state.json` | Last result and submission journal; never deleted automatically |
| `codexresumer.log` | Local status log, rotated to `.log.1` at 1 MiB |

Default settings:

```toml
detection_interval_seconds = 300
grace_minutes = 2
composer_retry_minutes = 10
```

Restart after editing settings. Invalid settings or a corrupt journal prevent
startup instead of silently falling back to defaults. To update, exit the app
and replace only `codexresumer.exe`; settings and state are preserved.

## How it decides when to send

- One normal instance per Windows session.
- You select a currently accessible, named Codex chat. The selector retries for
  about 30 seconds while the chat's accessibility tree warms up.
- Keep that chat open in its window. Other chats are never opened or selected.
  If the window, process, chat document or its title changes, inspection is
  suspended; if the chat is rebuilt, cancel and select it again. Avoid switching
  between identically titled chats in an armed window.
- Only supported English warning text inside an accessible alert/status area or
  an identifiable usage-limit banner counts. Ordinary chat history and generic
  live regions never trigger a send, and unrecognized layouts never cause a
  speculative send.
- Recognized forms are `try again at h:mm AM/PM` and
  `rate limit resets on/at h:mm AM/PM`, including 24-hour times, read as Windows
  local time. Conflicting, stale, more than six hours away or ambiguous
  daylight-saving times are rejected. Longer (e.g. weekly) quotas are not handled.
- After a reset is detected the chat is checked every 30 seconds or at the due
  time. If the warning disappears, the app disarms without sending. After sleep
  it rechecks on wake; it neither wakes the PC nor prevents sleep.
- Before sending it rechecks the chat identity, whether a reply is still running,
  and the message box. Any draft, including an unsent `continue`, is protected:
  a draft, busy chat or missing message box is retried for up to ten minutes
  after the scheduled time, then the app stops without sending.
- The submission intent is written to the journal before the message box is
  edited. The text is set through UI Automation and re-read until it is exactly
  `continue`, then the single enabled Send button is invoked. There is no
  keyboard, mouse or clipboard simulation.
- Success is verified by a new message, or an empty message box together with
  generation starting. An uncertain send is never retried automatically, and the
  journal blocks another attempt for the same chat and reset.
- Cancelling or exiting stops work before its next edit or send step; a send
  already invoked cannot be undone.
- Logs record steps, timings and the shape of the message box value (length,
  whether it matches), never draft or conversation text.

## Diagnostics and development mode

```powershell
# Read-only probe: never edits or sends; omits drafts and conversation text.
.\codexresumer.exe --probe --output .\probe.txt

# Synthetic tray app with its own data folder and instance; no real Codex access.
.\codexresumer.exe --development --details

# Inspect the layout at 150% (144) or 200% (192) DPI, development only.
.\codexresumer.exe --development --details --preview-dpi 144

# Graceful exit of a running copy; add --development for the simulator.
.\codexresumer.exe --exit
.\codexresumer.exe --version
```

The development tray's **Simulation** submenu offers reset, no-limit, draft,
unavailable chat, running chat and uncertain-send scenarios. Development mode
uses only a `development` folder beside the executable and never touches a real
chat.

## Build from source

Requires Windows x64 with the Visual Studio C++ build tools and Windows SDK, and
[rustup](https://rustup.rs/). `rust-toolchain.toml` selects the pinned Rust
version and components automatically.

```powershell
cargo install cargo-llvm-cov --locked
powershell -NoProfile -File scripts/check.ps1     # format, Clippy, tests, coverage gate
pwsh -NoProfile -File scripts/package.ps1         # release build and portable ZIP in dist\ (PowerShell 7)
cargo dev                                         # run the development simulator
```

Automated tests use only synthetic data. Real limit detection and sending to a
live chat need manual acceptance checks; the automated tests alone do not prove
them. See [docs/RELEASING.md](docs/RELEASING.md) for the release process.

## License

MIT. See [LICENSE](LICENSE). Release archives include the licenses of linked
third-party crates in `THIRD_PARTY_LICENSES.txt`.
