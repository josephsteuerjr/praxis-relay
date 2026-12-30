# Optional Codex voice bridge for Praxis Relay

The bridge is needed for **listing voices and reading text aloud**. For incoming
recordings, Relay handles `/v1/voice/transcribe` itself. You do not need this
Python service or a Codex CLI installation for ordinary Relay chat.

Use the `bridge/` directory from the matching Relay source tag. The desktop and
headless installers do not install or update it. Keep the directory name and run
commands from its parent directory. This is a loopback service for one trusted
operator, not a public endpoint or a browser API.

## Install dependencies and run the offline tests

Use CPython 3.12 and a dedicated virtual environment **outside** the source tree.
For example, on a POSIX shell:

```sh
python3.12 -m venv "$HOME/.relay-voice-venv"
. "$HOME/.relay-voice-venv/bin/activate"
python -m pip install -r bridge/requirements.txt
python -B -m unittest -v bridge.tests.test_bridge
```

On Windows use `py -3.12 -m venv "$HOME\.relay-voice-venv"` and
`& "$HOME\.relay-voice-venv\Scripts\Activate.ps1"` in PowerShell, then run the
same two `python` commands.
The tests use a synthetic subprocess, loopback HTTP and real local WebRTC/Opus.
They do not require a login, microphone, speakers or access to a model. Passing
them does not establish that an account has access to Codex Realtime.

## Configure two processes

1. Sign in to **Relay** as usual. It needs a working subscription for dictation.
2. Install the official **native** Codex CLI 0.180.0 separately. Point
   `PRAXIS_VOICE_CODEX` at the binary itself (`codex.exe` on Windows), not an
   npm launcher, shell script or `.cmd` file. The default lookup is `codex` on
   `PATH`. Relay's protocol version setting does not install or select this
   executable. The bridge uses experimental app-server RPCs: test again before
   changing CLI versions.
3. For the bridge, set `CODEX_HOME` to an absolute, private, empty directory
   outside any project. With that variable set and the same isolated OS user
   and credential store, run the native `codex login` and sign in with ChatGPT.
   Do **not** copy or share Relay's login files. Use a dedicated profile with no
   hooks, plugins, tools, custom providers, instructions or endpoint overrides.
   The bridge does not log in for you. The CLI manages its own session.
4. Configure the following environment settings before starting either process.
   Use a local secret manager for the shared key. Never put it in a repository,
   URL, browser, shell history or published log.

| Variable | Set on | Value |
| --- | --- | --- |
| `PRAXIS_VOICE_KEY` | Relay and bridge | Same **new random** secret, 32–256 printable ASCII characters without spaces. Keep it separate from Relay's client/admin credentials and model keys. |
| `RELAY_PORT` | Relay and bridge | Relay's actual listening port (normally `5011`). The bridge does not read Relay's saved settings. |
| `PRAXIS_VOICE_BRIDGE_PORT` | Relay and bridge | A different free port, default `5027`. |
| `CODEX_HOME`, `PRAXIS_VOICE_CODEX` | Bridge only | Dedicated profile directory and native binary from steps 2–3. |

5. Start the Relay API, e.g. `praxis-relay-headless serve`. In another terminal
   with the bridge environment active run `python -m bridge.server`. Both must
   share the same `127.0.0.1` network namespace; separate containers normally
   do not. Keep both ports private. WebRTC needs outbound UDP to the provider.
   No external STUN/TURN server is configured. SDP can reveal local address
   candidates to the provider.

**Data and quota:** the CLI sends your text to Codex Realtime and receives audio.
The bridge buffers the entire phrase and submits the audio once more, as a
16 kHz WAV, to Relay's `/v1/voice/transcribe` for an independent check. This
consumes quota and adds latency. The active Relay account can differ from the
CLI account; switching Relay slots does not switch the synthesis profile.
Only send material you may share with both. Allow Relay to accept the nested
request while speech is in progress. Do not serialize both routes behind one
slot.

## Test through Relay

Use **Relay's port**, not the bridge's. Send `POST` with
`Content-Type: application/json` and `Authorization: Bearer <PRAXIS_VOICE_KEY>`. No browser
`Origin`, query string or content encoding. For example, this Python snippet
reads the account's voice setting without changing it or playing audio:

```python
import http.client, json, os

conn = http.client.HTTPConnection('127.0.0.1', int(os.getenv('RELAY_PORT', '5011')), timeout=65)
try:
    conn.request('POST', '/v1/voice/voices', json.dumps({'model': 'gpt-6.2-sol'}), {
        'Content-Type': 'application/json',
        'Authorization': 'Bearer ' + os.environ['PRAXIS_VOICE_KEY'],
    })
    response = conn.getresponse()
    print(response.status, json.load(response))
finally:
    conn.close()
```

- `/v1/voice/voices` takes only `model`. `voices` contains lowercase IDs in both
  the account catalog and Realtime v3. `selected` is the current preference or
  `null` if it is incompatible. The bridge queries voice settings with
  `spokenLanguage: ru`; it asks for playback in the text's original language.
- `/v1/voice/speech` takes only `model`, `voice` and `text`. For example, if the
  catalog says `selected` is `cove`, send
  `{"model":"gpt-6.2-sol","voice":"cove","text":"Good evening!"}`.
  Text must be nonblank, at most 3,000 UTF-8 bytes and free of NULs.
  The response is `application/x-ndjson`: one or more `{"type":"audio","pcm":"…"}`
  lines (base64 mono PCM16LE at 24,000 Hz), then `{"type":"done"}`. Discard the
  result on HTTP failure, an `error` frame or disconnect without `done`.
- `model` is one of `gpt-6.2-sol`, `gpt-6.2-astra`, `gpt-6.3-astra`. It identifies
  the author model requested for the Codex thread. Realtime v3 is a separate
  media session. The caller must establish who actually wrote the text.

## Voice selection and failures

`voice` **checks** the account preference; it does not change it. An unknown
voice gives `voice_unavailable`; a supported but inactive one gives
`409 voice_not_selected`. To change it, stop voice requests and use ChatGPT
settings or run `python -m bridge.choose_voice` in an interactive terminal with
the same dedicated profile. This changes the voice **across the entire ChatGPT
account**. Blank input cancels. The helper requires an explicit confirmation
and reads the setting back. If interrupted after submission, check the account
before retrying. There is no HTTP method for changing the preference. Checking
it before and after generation does not prove which timbre was produced.

Each operation starts a fresh `codex app-server --listen stdio://`. Speech uses
an ephemeral read-only thread in an empty temporary directory. The outgoing
track contains generated silence, not microphone input. Unexpected tool or
handoff requests fail playback. A clean profile and OS isolation still matter:
the bridge cannot prevent provider-side processing or logging.

Before releasing any PCM the bridge checks the assistant transcripts, a
continuous audio timeline through the end of one turn, a non-silent signal,
orderly closure and a matching dictation without a text hint. Dictation compares
words ignoring case and punctuation. Names, numbers and abbreviations can cause
`transcript_mismatch`; the checks do not guarantee perfect pronunciation or
lossless audio. A failed dictation also prevents playback. The bridge admits two
operations concurrently (`429 bridge_busy` beyond that), with timeouts of 50 s
for the catalog and 300 s for a phrase, plus cleanup. It does not resubmit a
failed phrase. Local cancellation does not prove that remote usage stopped.
