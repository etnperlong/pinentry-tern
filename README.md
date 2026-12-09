# pinentry-tern

A GnuPG pinentry that renders the passphrase prompt as a native Tern dialog
instead of a TUI popup or a toolkit window. When gpg-agent asks for a
passphrase and the request comes from a Tern pane, `pinentry-tern` opens a new
Tern pane beside that one and shows a passphrase dialog there. When no Tern
viewer is attached it execs the previous pinentry, so gpg keeps working
exactly as before.

```mermaid
flowchart LR
    G[gpg / gpg-agent] -- Assuan on stdio --> P[pinentry-tern]
    P -- Tern attached --> T[new Tern pane]
    T --> D[passphrase dialog]
    D -- typed value over a private socket --> P
    P -- passphrase --> G
    P -- no Tern --> F[fallback pinentry]
```

The binary is a single static executable (musl on Linux, system libc on
macOS). Windows is not supported.

## Requirements

- GnuPG 2.2 or newer (`gpg-agent`).
- [Tern](https://stencil.so) with `tern` on `PATH` for the in-pane dialog.
- Linux (x86_64, aarch64) or macOS (Intel, Apple silicon).
- A Rust toolchain (1.88+) only if you build from source.

## Install

### From a release binary

Download the asset for your platform from
[Releases](https://github.com/etnperlong/pinentry-tern/releases):

| Platform | Asset |
| --- | --- |
| Linux x86_64 | `pinentry-tern-x86_64-unknown-linux-musl` |
| Linux aarch64 | `pinentry-tern-aarch64-unknown-linux-musl` |
| macOS Intel | `pinentry-tern-x86_64-apple-darwin` |
| macOS Apple silicon | `pinentry-tern-aarch64-apple-darwin` |

```sh
VERSION=0.1.0
TARGET=x86_64-unknown-linux-musl   # or aarch64-unknown-linux-musl, x86_64-apple-darwin, aarch64-apple-darwin
BASE="https://github.com/etnperlong/pinentry-tern/releases/download/v$VERSION"

curl -fLO "$BASE/pinentry-tern-$TARGET"
curl -fLO "$BASE/SHA256SUMS"
grep " pinentry-tern-$TARGET\$" SHA256SUMS | sha256sum -c -
# macOS has no sha256sum; use: grep ... | shasum -a 256 -c -
gh attestation verify "pinentry-tern-$TARGET" --repo etnperlong/pinentry-tern

mkdir -p ~/.local/bin
chmod +x "pinentry-tern-$TARGET"
mv "pinentry-tern-$TARGET" ~/.local/bin/pinentry-tern
```

`gh attestation verify` needs the GitHub CLI; it checks the build provenance
GitHub Actions signs for every released binary.

### With cargo

```sh
cargo install --git https://github.com/etnperlong/pinentry-tern
```

The binary lands in `~/.cargo/bin/pinentry-tern`; use that path in the
`gpg-agent.conf` block below.

### Through the Tern plugin

The plugin in [`plugin/`](plugin) downloads the pinned release asset for the
running machine into `~/.local/bin` and verifies it against the SHA-256 in
`plugin/pins.json`:

```sh
tern plugin install github.com/etnperlong/pinentry-tern/plugin
```

Then run the palette command **pinentry-tern: Settings** (block kind
`pinentry-tern.settings`). Its **Download v<version>** button fetches the
release binary for the current machine, checks it against the pinned
SHA-256, and installs it to `~/.local/bin/pinentry-tern`; nothing is fetched
until you click. **Install** and **Uninstall** wrap the CLI steps below, and
**Refresh** re-reads the local state.

The plugin's host half sets `PINENTRY_USER_DATA=tern-pane:<pane>` on every
new shell pane (unless the inherited environment already has a non-empty
one), which tells the pinentry which block to split beside.

## Setup

```sh
pinentry-tern install
```

`install` points the `pinentry-program` in `~/.gnupg/gpg-agent.conf` at this
binary's absolute path. It asks `[y/N]` first; `-y` skips the prompt, and
without a TTY it refuses unless `-y` is given. The original file is backed up
once to `gpg-agent.conf.pinentry-tern.bak`, only the marked lines are
rewritten, and `gpgconf --reload gpg-agent` runs at the end — that may clear
passphrases the agent had cached. Running it again when already installed
prints "already installed" and exits 0.

```sh
pinentry-tern status          # human-readable
pinentry-tern status --json   # for scripts
```

`status` reports the homedir, config path, whether the effective
`pinentry-program` is this binary, the fallback pinentry, the `tern` binary,
and the agent's cache settings. Fields may be `null` when unknown.

```sh
pinentry-tern uninstall
```

`uninstall` removes the marked block and restores the previously active
`pinentry-program` line, then reloads gpg-agent. It exits 0 when nothing was
installed.

## gpg-agent.conf

`install` writes:

```conf
#pinentry-tern# pinentry-program /usr/bin/pinentry-gtk
# BEGIN pinentry-tern
pinentry-program /home/u/.local/bin/pinentry-tern
# END pinentry-tern
```

Each `pinentry-program` line it replaces is kept, commented, with the
`#pinentry-tern# ` prefix; the last one is the fallback used outside Tern.
Editing the block by hand works too — keep the two marker lines.

## How the pane is chosen

gpg forwards `PINENTRY_USER_DATA` from the requesting shell to gpg-agent and
from there to the pinentry. The Tern plugin fills it with the requesting
pane's id, so the dialog splits beside that pane; without the hint the
dialog opens next to the focused pane. The hint is untrusted: a stale or
forged pane id falls back to the focused pane.

## Security notes

- The passphrase never enters the Tern surface document. The dialog's field
  renders bullets only; the typed value is sent straight to the pinentry
  process over the dialog's private socket.
- `CONFIRM` requests are denied without asking. Any process running as you
  can send Tern input (`tern send`) and forge a click, so a confirmation
  dialog cannot prove you approved anything. `MESSAGE` requests are shown.
- Processes with your user id are not a security boundary toward each other.
  The same is true of any pinentry: a program that can read your session can
  keylog it.
- The binary lives in a user-writable path (`~/.local/bin`) by design. It
  runs unprivileged and needs no setuid bit; keep the directory writable only
  by you.

## Outside Tern

If no Tern viewer is attached, or the dialog cannot be created, the binary
execs the fallback pinentry (the last `pinentry-program` that was active
before `install`) with the same arguments. SSH sessions, sudo, and remote
gpg calls therefore behave as they did before.

## Release process

1. Bump `version` in `Cargo.toml` and the matching version in
   `plugin/plugin.toml` (CI fails when they differ), commit and push to `main`.
2. Run the **Release** workflow on `main` from the Actions tab with the tag,
   for example `v0.2.0`. Don't create the tag yourself.
3. The workflow checks the tag and both versions, builds the four binaries,
   strips them, attests their provenance, and uploads them with `SHA256SUMS`
   to a draft release.
4. It then commits `plugin/pins.json` with the new version, download base and
   hashes to `main` through the GitHub API (signed by GitHub, shown as
   Verified). The commit fails rather than races when `main` moved during the
   build; run the workflow again.
5. Finally it publishes the release, which creates the tag on the pins commit.
   The tag is unsigned. The tagged tree differs from the built one only in
   `plugin/pins.json`, so a checkout of the tag carries pins that match its
   binaries.

## License

MIT. See [LICENSE](LICENSE).
