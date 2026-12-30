# Platform packages

All packages contain the same shared Rust service and embedded Tauri frontend.
`bundle.py` packages binaries already built on the target operating system; it
does not cross-compile them or download executable dependencies.

- Windows: use the **-portable.zip** with versioned desktop and headless executables. The second ZIP is for existing updaters; the two contain the same programs. Desktop updates use Windows PowerShell, without elevation. Do not mix the two archives in one installation.
- macOS: Intel x86_64, Apple Silicon arm64 and Universal `.app`/DMG packages,
  each with a headless archive. Intel is built and exercised natively on Tahoe. Universal
  packaging combines separately built Intel and Apple Silicon binaries with
  `lipo`, checks their architectures, and signs the finished app ad hoc.
- Linux x86_64: DEB and RPM install desktop/headless binaries, a desktop entry,
  icon, licenses and build passport. Neither package starts services or modifies
  user credentials. Removing/upgrading the package preserves per-user data.

Default data locations:

| System | Directory |
| --- | --- |
| Windows | `local_auth` next to the executable |
| macOS | `~/Library/Application Support/praxis-relay` |
| Linux | `$XDG_DATA_HOME/praxis-relay`, otherwise `~/.local/share/praxis-relay` |

`RELAY_AUTH_DIR` wins on every platform. `RELAY_LOCAL=1` retains the explicit
working-directory embedding contract. A pre-existing adjacent `local_auth`
directory remains a portable installation. Unix data roots are private (0700),
and newly written account tokens/client keys/control capabilities are 0600.
Do not place a portable data directory inside a read-only application bundle.

On Unix, the optional `instructions.txt` lives in the data directory unless
`RELAY_INSTRUCTIONS_FILE` specifies another file. Windows keeps its existing
next-to-executable instruction-file behavior.

## Runtime dependencies

Windows 10/11 x64 release builds carry the VC runtime code they need. Neither
executable requires a separate Visual C++ redistributable installation. The
desktop uses the Universal CRT included with Windows and requires the Microsoft
Edge WebView2 runtime. Packaging checks normal and delay-loaded DLL imports.
The system UCRT is documented by [Microsoft](https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment).

The desktop uses system WebKit: WKWebView on macOS and WebKitGTK 4.1 on Linux.
DEB/RPM dependency metadata installs the GTK/WebKit/AppIndicator runtime.
Browser sign-in requires Python 3.10+ with SSL. Native device-code sign-in,
chat and dictation do not require Python. The optional Codex voice catalog
and synthesis use a separate bridge (Python 3.12 and native Codex CLI 0.180.0)
from the matching source tag. The installers do not include it.
Finder launches probe Python.org and Homebrew installation locations directly.
The headless program has no graphical runtime dependency; Linux additionally
needs the system OpenSSL runtime and trusted CA certificates.

macOS Close/Minimize hide to the menu-bar icon and remove the Dock icon;
restoring the window restores normal Dock activation. Command+Q quits and stops
the relay. Linux tray controls use their context menu. If no notification host
is available, the window minimizes normally and remains on the taskbar instead
of disappearing. Opening the desktop entry again restores the existing window.

## Signing

An ad-hoc macOS signature verifies bundle integrity but is not Apple Developer
ID signing or notarization. macOS can require approval in Privacy & Security for
an Internet download. The release must state the actual signing status; never
claim a notarized app without a verified notarization ticket.
