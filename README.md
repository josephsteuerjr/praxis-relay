# Praxis Relay

**1.6.0 · [Download for your platform](https://github.com/josephsteuerjr/praxis-relay/releases/tag/v1.6.0)**

New: background update checks, login startup and extended Codex context metadata.

[Codex dictation and speech](#codex-voice) for local API clients. Both are off by default. Existing installations can keep using chat without any new dependencies.
Relay supports model-directed video inspection, ten-minute audio, signed updates with manual installation and a
[client guide for agents](AGENT-GUIDE.md). The relay keeps the model catalog
dynamic. `gpt-6.3-astra` is available when supported by the active account.
The offline Codex protocol fallback is 0.180.0. Automatic version discovery and
the explicit `RELAY_CODEX_VERSION` override remain available.

A local OpenAI-compatible API backed by your ChatGPT subscription. A native
**Tauri desktop app** and a separate **headless executable** share one Rust
service for login, logout, quotas and account switching.

The relay is an independent program. The displayed Codex version identifies the
upstream protocol. Only the optional voice catalog and synthesis require Codex CLI.

## Platform downloads

Version 1.1 adds macOS **Intel + Apple Silicon** application bundles and a DMG,
Linux x86_64 **DEB and RPM** packages, and standalone Unix headless archives.
The same beige, frameless interface and shared account service run on each OS.
Linux packages include both executables and integrate with the application menu.
See [platform packaging and requirements](packaging/README.md).

macOS bundles are signed ad hoc, not notarized with Apple Developer ID; macOS
can require approval in Privacy & Security for an Internet download. The minimum
macOS version is 13.3. The Linux desktop uses GTK 3 and WebKitGTK 4.1; DEB/RPM
metadata installs the runtime dependencies. Debian 12 and Fedora 44 are the
installed-package validation targets. A headless archive needs no display.

## Codex voice

These are Relay-specific JSON APIs, not the OpenAI Audio API or a new desktop chat mode.
At startup, provide a separate random `PRAXIS_VOICE_KEY` (32–256 printable ASCII
characters without spaces, distinct from the client key). Send it only as a
Bearer token from a trusted local client. Do not expose it to browsers. Without
this configuration, the three voice routes return `503 voice_disabled`.
Keep `PRAXIS_VOICE_BRIDGE_PORT` (default `5027`) different from Relay's port,
even for dictation alone.

- **Dictation** uses the active Relay subscription. `POST /v1/voice/transcribe`
  takes `model` and `wav` (Base64 mono PCM16, 16 kHz, canonical WAV, up to 600 s)
  and returns `text`. No CLI or bridge needed.
- **Voice catalog and synthesis** require the optional [bridge and setup instructions](https://github.com/josephsteuerjr/praxis-relay/tree/v1.6.0/bridge),
  available in the tagged source, not bundled in the platform packages. Use
  Python 3.12 and the native Codex CLI 0.180.0 with a separate, clean ChatGPT
  login. Never share a session file with Relay. `POST /v1/voice/voices` takes
  `model` and returns `voices` and `selected`. Use the selected voice only;
  changing the preference affects the entire ChatGPT account.
- `POST /v1/voice/speech` takes `model`, `voice` and `text` (up to 3,000 UTF-8 bytes).
  Codex Realtime receives the phrase. The bridge sends the audio back for
  verification via Relay dictation, potentially on a different account. Allow
  for both requests and their quota usage. Audio is buffered before delivery;
  discard incomplete responses. Verification can reject valid speech and does
  not guarantee pronunciation. See the [wire format](AGENT-GUIDE.md#voice).

Allowed `model` values: `gpt-6.2-sol`, `gpt-6.2-astra`, `gpt-6.3-astra`.
The client declares the model; the field neither authenticates the author nor
selects the underlying dictation or Realtime model. Availability depends on
account access and experimental Codex features. Only submit material you may share.

## Inspect local video

Start the desktop API or run `praxis-relay-headless serve`. Install FFmpeg 5.1+
with both `ffmpeg` and `ffprobe` on PATH for this optional command. In a second terminal, run:

```text
praxis-relay-headless video-read clip.mp4 "What changes between the two jumps?"
praxis-relay-headless video-read --json --audio demo.mp4 "When does the click happen?"
```

The CLI sends up to four overview frames to `gpt-6.3-astra`. The model can
call the client function `video_read` to choose a shorter interval, frame
rate and width. The client decodes that interval locally and sends up to 16
timestamped JPEGs. The server never opens a path supplied in a chat request.
`--audio` includes the first soundtrack (up to 600 seconds) in each request.
Only process trusted files you may share with the provider. Repeated requests
consume subscription quota. The original video file stays on your machine.

Use `--json` to inspect `answer`, `video`, `reads` and per-request `usage`.
Sampling uses the requested time grid and skips gaps in the source. Check
each read’s `timestamps_seconds` for the actual frame times. A clip with an
unknown `video.average_fps` can still be read if its frames have distinct
timestamps. The client skips attached cover art.
An empty `reads` means the model only saw the overview. Select a different
vision and tool capable model with `--model ID`. See the
[agent guide](AGENT-GUIDE.md) for limits and platform paths.

## Updating

**First upgrade from 1.2.0 or earlier** — download the matching package from
[GitHub Releases](https://github.com/josephsteuerjr/praxis-relay/releases/latest)
once, verify its SHA-256 against `SHA256SUMS`, wait for requests to finish and
quit the old process. Extract the Windows ZIP without the `-portable` suffix (both executables) or the contents
of the Unix headless folder over the old program files. Keep `local_auth` and
any `RELAY_AUTH_DIR` override intact. Use the normal installer for managed apps.

Starting with 1.3.0, use **Настройки → Данные → Проверить обновления** and confirm
the proposed version and platform. Windows waits for active requests, installs
the portable files and reopens the window with the same API state. No background
installation takes place. For headless use the following commands.

```text
praxis-relay-headless update-check
praxis-relay-headless update
```

Run the second command after requests finish and all processes using the portable
folder have exited. Restart `serve` as usual. On macOS applications and packaged
Linux installations the updater saves a verified DMG, DEB or RPM in Downloads.
The GUI asks the OS to open it. Quit the old app and finish installation with
Finder or the package manager. Embedded copies are managed by their host.

The updater accepts a newer stable GitHub release for this repository, verifies
`UPDATE.json.sig` against a pinned Ed25519 key and checks package length and
SHA-256 before extraction. It replaces only named program files and documents.

The desktop checks at launch and every four hours, even in the tray. Under
**Настройки → Поведение**, control checking, background downloads and system
notifications separately. All three default to on. Manual checks remain available
when automatic checks are disabled. Starting the app at login is opt-in and
independent of hiding the window and starting the API.

Windows: use the **-portable.zip** for new installations. The ZIP without that
suffix keeps older updaters working. An upgrade from 1.5 still uses its old
filenames and may leave a `.relay-previous-*` backup. Starting with the new
updater, a separate Windows PowerShell process switches to versioned executables
in the same directory. It keeps the old programs until launch checks succeed.
After an interruption, repeat the update: the verified download can be reused;
a damaged cache is discarded. Update custom scripts to use the new EXE names. Shortcuts pointing directly to the replaced programs are updated in the current user’s Startup, Desktop and Programs folders and beside the EXEs, not inside subfolders. Check pinned shortcuts yourself. Modified documents are preserved; for a standalone EXE, get the documentation from the release archive.
Keep your profile in place. Do not mix releases in one folder by hand.

For independent verification, the Ed25519 public key (raw, Base64) is
`UKnzWbyUmobt+3oXBAd3K1MNQqq2qf4605cASHeLtAs=`. The 64-byte detached
signature covers the exact bytes of UPDATE.json, including the final newline.

## Desktop

Run `praxis-relay-desktop-1.6.0.exe` from the **-portable.zip** archive. The Russian interface provides two account slots,
device-code and browser sign-in/cancellation, replacement sign-in, logout, deliberate switching,
per-account quotas, API start/stop, port settings and session activity.
Sign in and start the API, then copy the base URL into your client.

Minimize and close hide the native window from the taskbar into its tray icon.
Click the icon to restore it. Its **Exit and stop the relay** item quits the app.
There is no companion console window. A failed tray initialization cannot hide
the window and strand the running program.

## Headless

On Windows use `praxis-relay-headless-1.6.0.exe` in place of `praxis-relay-headless` below. If you upgraded through 1.5.0, use the unversioned EXE names until your next upgrade.

`praxis-relay-headless` has no Tauri, WebView, tray or display dependency.

```text
praxis-relay-headless serve --headless
praxis-relay-headless status
praxis-relay-headless login primary --device-auth
praxis-relay-headless login primary
praxis-relay-headless login secondary
praxis-relay-headless switch secondary
praxis-relay-headless limits primary
praxis-relay-headless logout primary
praxis-relay-headless logout all
praxis-relay-headless cancel_login
praxis-relay-headless stop
```

Use a second terminal for controls while the service runs. Applicable commands
also work offline. `login` defaults to `primary`. Put both executables in the
same directory to share storage; run one server mode per installation at a time.
`--help` and `--version` require no credentials. Startup without an account keeps
management available after the last logout.

Headless control requires a random per-run capability from `local_auth/control.json`.
The control route rejects missing/wrong capabilities and browser Origin headers.
Do not share this file or the data directory.

For a Linux service, use a writable persistent directory for every command:

```sh
RELAY_AUTH_DIR=/var/lib/praxis-relay ./praxis-relay-headless serve --headless
```

Use `login [primary|secondary] --device-auth` for a remote or headless host.
The terminal prints a verification link and one-time code; open that link on any
device, sign in and enter the code. The command waits for completion; Ctrl+C
cancels only its own pending login. The code expires after at most 15 minutes.
The desktop offers **Войти по коду**, with copy-code and cancel controls.
Enable device-code login in ChatGPT security settings or workspace permissions
first. If unavailable, choose browser sign-in. No Codex CLI is required for Relay login.

Browser sign-in (`login` without the flag) uses Python and a loopback callback
on port 1455; a remote host needs callback forwarding for that method. Device-code
sign-in and ordinary chat requests require neither Python nor a local browser.

## Login and storage

Python **3.10+** is needed for browser login. Device-code login is native Rust. Windows discovery probes `python.exe`,
`py -3`, then `python3.exe` and verifies a real interpreter with SSL. Microsoft
Store aliases are rejected. `RELAY_PYTHON` is an explicit executable override;
an invalid override is reported rather than silently ignored.

On Windows the data directory defaults to `local_auth` next to the executable.
macOS uses `~/Library/Application Support/praxis-relay`; Linux uses
`$XDG_DATA_HOME/praxis-relay` or `~/.local/share/praxis-relay`. Both GUI and CLI
select the same path. A pre-existing adjacent `local_auth` remains portable.
`RELAY_AUTH_DIR` overrides it. Embedding hosts with `RELAY_LOCAL=1` retain the
working-directory `local_auth` contract. Login, serving, refresh and logout all
use the same directory. The relay does not discover, borrow or modify credentials
from `~/.codex` or `~/.opencode`.

Both legacy `local_auth/auth.json` and existing
`local_auth/accounts/primary/auth.json` layouts are supported. The second slot is
`local_auth/accounts/secondary/auth.json`. Before replacement credentials are installed,
a failed or cancelled sign-in preserves the previous account. Once validated
replacement credentials are installed, later cancellation or persistence failure
does not roll them back; a successful sign-in replaces them atomically.
Logout removes the selected relay slot. Existing requests may finish their leased
turn; new requests re-read current credentials. It does not remotely revoke an
upstream session or sign out another application.

## Client connection and API

Default base URL: `http://127.0.0.1:5011/v1`. Copy the client API key from the
desktop connection card or headless `status`. A new installation generates a
47-character key starting with `sk-` and stores it in `local_auth/api-key.txt`.
The same key survives restarts, account changes and switching between desktop
and headless. Missing or incorrect client keys are refused for generation.
`RELAY_API_KEY` explicitly overrides it for embedding hosts without modifying
the saved default. This local credential is separate from subscription tokens.
The listener always binds to loopback; do not share the key or data directory.

- `POST /v1/chat/completions` (also `/chat/completions`): final JSON with `stream`
  false/absent, SSE with true; tool calls and vision. Omitted tool `strict` stays
  false. In strict schemas the relay moves `uniqueItems: true` to an instruction
  on the wire. Validate uniqueness in the client before executing a function.
  SSE sends one final choice followed by `[DONE]` only on successful completion.
  A partial tool call or text without that terminal cannot authorize execution.
  Send at most one `input_audio` part per request, in a user message.
  Supply standard Base64 of a canonical mono PCM16 16 kHz WAV, up to 600
  seconds inclusive (9,600,000 samples). This applies to audio alone and to
  the soundtrack sent with ordered video frames. Supply up to 20 image parts
  across the whole request. There is no MP4 upload. For speech see [Codex voice](#codex-voice).

  Check `GET /health` for `chat_limits.max_audio_seconds`, `max_request_bytes`
  and `max_image_parts`. The published 1.3.0 build has no `chat_limits` and
  accepts only 30 seconds. Model support depends on the selected account.
  A ten-minute WAV takes 25,600,060 bytes in Base64. The entire UTF-8 JSON
  body, including text, frames, history and tools, must fit in 32 MiB
  (33,554,432 bytes). Send fewer or smaller frames or split the time interval
  if necessary. Extra audio samples return HTTP 400, an oversized body 413.
  Long replies can take over a minute to start. The client examples allow
  300 seconds per blocking socket operation for both JSON and SSE.

  Optional `cache_control` metadata on content blocks and tool declarations is
  accepted and ignored for compatible clients such as Ouroboros. These hints do
  not enable Anthropic cache/TTL semantics on the Codex subscription route;
  `prompt_cache_key` retains its existing behavior. Other content/tool fields
  remain strictly validated.
- `GET /v1/models`: backend-discovered catalog with bounded caching and fallback.
  `context_window` and `max_context_window` retain Codex values; `context_length`
  and `meta.n_ctx_train` expose the largest positive window reported for the model.
  This is not a guarantee of accepted prompt size. Allow room for the response.
  Optional `service_tiers` and `additional_speed_tiers` preserve the selected
  model's advertised processing capabilities. Missing metadata is unknown;
  explicit empty arrays advertise no additional tier. The desktop/headless
  `models` control includes the same model documents in its `data` field.
  Its `relay_catalog` object, like `model_catalog` in `/health`, names the
  source (`live`, `stale`, `fallback` or `static`) and the account `slot` whose
  credentials fetched the list (`null` for the built-in list). A deliberate
  switch to another slot refreshes the catalog on the next read; until that
  succeeds, the previous slot's list keeps serving as `stale`. Signing a slot
  out, or in again, discards the list its old credentials fetched: the next
  read refreshes at once, and until that succeeds the built-in list serves as
  `fallback`.
- `GET /v1/limits`: active-account usage. Authoritative exhaustion may cause
  failover. Desktop per-account inspection is read-only and spends no model turn.
- `GET /v1/account`, `POST /v1/account/switch` with `{"slot":"secondary"}`:
  inspect/select slots. Browser-origin account mutations are refused.
- `POST /v1/images/generations`, `POST /v1/images/edits` (also without `/v1`):
  final image JSON through the same subscription, initially `gpt-image-2`.
  An interrupted image request is not automatically retried.
- `GET /v1/images/models`, `GET /health`: capability metadata and liveness.

### Fast mode

Clients can opt in per request on either chat endpoint, in desktop or headless
mode. Set `"service_tier":"fast"` or `"service_tier":"priority"`. The relay
sends the canonical `priority` value to Codex Responses and keeps the requested
reasoning effort and conversation input independent of the processing tier.

```json
{"model":"gpt-5.6-sol","service_tier":"fast","stream":true,
 "messages":[{"role":"user","content":"Hello"}]}
```

The optional field also accepts `auto`, `default` and `flex`. Omission or `null`
keeps the existing upstream default. Invalid values and JSON types return
HTTP400 with `error.param` set to `service_tier`, before an upstream request.
Account and model availability are determined by Codex. Explicit processing-tier
requests retain their reasoning, cache and instruction parameters when rejected,
without a conservative retry that changes those values.

JSON responses and SSE chunks preserve the `service_tier` observed upstream.
An early observation is carried into later chunks, and a terminal observation
takes precedence. An explicit upstream null clears the earlier observation. A request for Fast mode may therefore return `default` if
upstream selects standard processing. If upstream never reports the field, the relay
also omits it. Fast mode can consume subscription allowance or credits at a
higher rate. Check your account's applicable terms before enabling it.

See [OpenAI Fast mode documentation](https://developers.openai.com/api/docs/guides/fast-mode)
and [Codex speed configuration](https://learn.chatgpt.com/docs/agent-configuration/speed).

A listed model is not proof of account entitlement. Quota exhaustion may move
new requests to a distinct configured account. The exhausted account is then
skipped as a failover target until the reset time the vendor reported, kept
between 60 seconds and 7 days, or for `RELAY_ACCOUNT_COOLDOWN_SECONDS`
(15 minutes by default) when no usable reset was reported. A deliberate switch
clears that wait. Additional model quota buckets remain separate; switching
accounts does not merge or transfer them.

## Desktop preferences and headless configuration

The frameless desktop uses its own window controls; close and minimize hide it
in the tray. Ctrl+1/2/3 and Ctrl+, open sections; Ctrl+Q exits. Paper palettes,
light/dark/system themes, six accents, text size, density, handwriting, grain
and reduced motion apply immediately. The client key is masked until revealed.

`local_auth/settings.json` also stores account labels, optional quota polling
while the window is visible, start-in-tray and API-on-launch preferences, port,
and request defaults (model, reasoning, parallel tools and instructions).
Existing port-only settings migrate without changing credentials or the key.
Changed API defaults are applied on the next API start; a running desktop
shows a restart action. Appearance changes do not restart the server.
Explicit environment variables take priority and their fields are marked read-only.

The headless CLI uses the same validated settings, offline or through the
authenticated controls of an already running process:

```sh
praxis-relay-headless configure patch.json
```

Example patch (unspecified fields are preserved):

```json
{"appearance":{"theme":"dark"},"labels":{"primary":"Work"},"defaults":{"reasoning":"high"}}
```

A missing/blank chat model uses the saved model, or the first listed catalog
model when no default was chosen. Explicit request values retain priority.
Additional instructions accompany either built-in instruction mode.
Fresh installations use the model's default reasoning depth. The desktop's
reasoning choices follow the selected model's advertised `reasoning_efforts`.
A missing catalog offers the model default until metadata is available.
Legacy saved `none` remains readable and is applied as the model default, with
an explanation in the desktop. Reading old settings leaves their file intact.
Explicit API requests retain the existing catalog-validation compatibility.

An existing nonempty `instructions.txt` / `RELAY_INSTRUCTIONS_FILE` remains a
complete per-request override; the desktop explains this and disables the
superseded instruction fields. No provider entitlement is inferred from a setting.

## Build

Rust 1.94+. The desktop also needs the Tauri platform prerequisites:
https://v2.tauri.app/start/prerequisites/
Its HTML/CSS/JavaScript frontend is embedded; no Node build or package install.

```sh
cargo test --locked -- --test-threads=1
cargo build --release --locked --bin praxis-relay-headless
cargo build --manifest-path desktop/Cargo.toml --release --locked --target-dir target
```

Outputs: `target/release/praxis-relay-headless` and
`target/release/praxis-relay-desktop` (`.exe` on Windows). Headless builds do not
compile desktop dependencies. Both lockfiles are committed. Docker builds only
the headless service; use host networking for its loopback listener.

Configuration: `RELAY_PORT`, `RELAY_AUTH_DIR`, `RELAY_LOCAL`, `RELAY_PYTHON`,
`RELAY_API_KEY`, `RELAY_CODEX_VERSION`, `RELAY_DEFAULT_MODEL`, `RELAY_EXTRA_MODELS`,
`RELAY_MODELS_TTL`, `RELAY_MODEL_DISCOVERY`, `RELAY_CONTEXT_LENGTH`,
`RELAY_INSTRUCTIONS`, `RELAY_INSTRUCTIONS_FILE`, `RELAY_REASONING_EFFORT`,
`RELAY_PARALLEL_TOOL_CALLS`, `RELAY_ACCOUNT_STATE_FILE`,
`RELAY_ACCOUNT_COOLDOWN_SECONDS`, `RUST_LOG`.

The protocol version is resolved at startup, with a built-in fallback and an
explicit override. Subscription access is confirmed by actual upstream requests,
separately from local build and UI checks. MIT license; vendored OpenAI login
components retain Apache-2.0 notices. See `LICENSE`, `LICENSE-APACHE`, `NOTICE`.
