# pinentry-tern

[![CI](https://img.shields.io/github/actions/workflow/status/etnperlong/pinentry-tern/ci.yml?branch=main&label=CI)](https://github.com/etnperlong/pinentry-tern/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/etnperlong/pinentry-tern)](https://github.com/etnperlong/pinentry-tern/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS-lightgrey)](#requirements)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange)](https://www.rust-lang.org)

A GnuPG pinentry that asks for your passphrase in a native
[Tern](https://stencil.so/tern) dialog. When gpg-agent needs a passphrase, a new
pane opens beside the one that asked, shows which key is being unlocked and
how long it stays cached, and closes once you confirm or deny. Without Tern,
your previous pinentry runs as before.

It works when nothing has a terminal to prompt on, such as a coding agent
signing commits in a Tern pane.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/dialog-dark.png">
  <img src="docs/dialog-light.png" width="720" alt="The pinentry-tern dialog in a Tern pane: a centered card asking for a test key's passphrase, with the requesting pane, the keygrip, the cache expiry, and Deny and Confirm buttons">
</picture>

## Requirements

- Linux (x86_64, aarch64) or macOS (Intel, Apple silicon)
- GnuPG 2.2 or newer
- Tern ([stencil.so/tern](https://stencil.so/tern)), attached to the machine where gpg-agent runs

## Install

Install the Tern plugin:

```sh
tern plugin install github.com/etnperlong/pinentry-tern/plugin
```

Then run **pinentry-tern: Settings** from the command palette, click
**Download**, then **Install**. The plugin places the binary in
`~/.local/bin/pinentry-tern` and points gpg-agent at it. In shells opened
after that, it also tells the dialog which pane asked, so the dialog opens
next to that pane.

<details>
<summary>Alternative: release binary</summary>

Download the asset for your platform from
[Releases](https://github.com/etnperlong/pinentry-tern/releases/latest),
rename it to `pinentry-tern`, make it executable, and put it on your `PATH`
(for example `~/.local/bin`). Then run:

```sh
pinentry-tern install
```

| Platform | Asset |
| --- | --- |
| Linux x86_64 | `pinentry-tern-x86_64-unknown-linux-musl` |
| Linux aarch64 | `pinentry-tern-aarch64-unknown-linux-musl` |
| macOS Intel | `pinentry-tern-x86_64-apple-darwin` |
| macOS Apple silicon | `pinentry-tern-aarch64-apple-darwin` |

</details>

<details>
<summary>Alternative: cargo</summary>

```sh
cargo install --git https://github.com/etnperlong/pinentry-tern
pinentry-tern install
```

</details>

`pinentry-tern install` backs up `gpg-agent.conf`, points it at the binary,
and reloads gpg-agent, which may clear passphrases it had cached. Add `-y` to
skip the confirmation.

## Usage

Use gpg as usual. The next time gpg-agent asks for a passphrase, the dialog
opens in Tern:

```sh
git commit -S -m "Signed from anywhere in Tern"
```

Type the passphrase and press Enter to confirm, or Escape to deny.

```sh
pinentry-tern status     # what gpg-agent uses and how long passphrases stay cached
pinentry-tern uninstall  # restore the previous pinentry
```

## Technical details

### How it works

```mermaid
flowchart LR
    G[gpg-agent] -- Assuan on stdio --> P[pinentry-tern]
    P -- Tern attached --> T[new Tern pane]
    T --> D[dialog]
    D -- passphrase over a private socket --> P
    P -- passphrase --> G
    P -- no Tern --> F[previous pinentry]
```

gpg-agent starts `pinentry-tern` as its pinentry. If a person has a Tern
window, web or phone client attached, it opens a pane with `tern split`, which
runs the dialog and draws it with the Tern Surface Protocol. The dialog
returns the passphrase over a Unix socket in a directory only you can enter.
A wrong passphrase shows the error in the same pane.

### gpg-agent.conf

`install` writes:

```conf
#pinentry-tern# pinentry-program /usr/bin/pinentry-gtk
# BEGIN pinentry-tern
pinentry-program /home/you/.local/bin/pinentry-tern
# END pinentry-tern
```

Every `pinentry-program` line it replaces stays in the file, commented out
with the `#pinentry-tern# ` prefix, and the last of them is the fallback.
`uninstall` removes the block and restores those lines. The original file is
backed up once to `gpg-agent.conf.pinentry-tern.bak`.

### How the pane is chosen

The plugin sets `PINENTRY_USER_DATA=tern-pane:<id>` in every new Tern shell,
unless you set that variable yourself. gpg passes it through gpg-agent to the
pinentry, which splits beside that pane. Without the hint, or when the pane
no longer exists, the dialog opens beside the focused pane. The hint only
decides placement.

### Outside Tern

When no Tern client is attached, `pinentry-tern` runs the fallback pinentry
with the same arguments: the last `pinentry-program` that was active before
`install`, else the system's `pinentry`. SSH sessions without Tern, and
machines where Tern isn't running, behave as they did before.

### Security notes

- The passphrase never enters the Tern surface document, which the session
  daemon replays to every window and `tern capture` can read. The field shows
  bullets only.
- `CONFIRM` requests are always denied. Any process running as you can send
  Tern input with `tern send` and click a button, so a yes/no answer proves
  nothing. A wrong click on a passphrase dialog is harmless, since the
  passphrase is still required. `MESSAGE` notices are shown.
- Processes running as the same user are not a security boundary, with this
  or any other pinentry. The binary disables core dumps and, on Linux,
  same-user ptrace.
- The binary lives in a user-writable path by design. Keep that directory
  writable only by you.

## Roadmap

- [ ] Windows support
- [ ] OpenPGP hardware tokens, such as YubiKey 5 and other OpenPGP smart cards

## Develop

### Set up

Fork the repository, then:

```sh
git clone https://github.com/<you>/pinentry-tern
cd pinentry-tern
```

You need a Rust toolchain (1.88+), GnuPG, and Tern for the dialog.

### Check and test

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

To try a build against gpg without touching your own keyring, use a scratch
GnuPG home:

```sh
cargo build
export GNUPGHOME=$(mktemp -d)
gpg --batch --pinentry-mode loopback --passphrase test --quick-gen-key 'Test <test@example.invalid>' ed25519 sign never
target/debug/pinentry-tern install -y
echo hello | gpg --clearsign   # the dialog opens in Tern; the passphrase is "test"
gpgconf --kill gpg-agent && rm -rf "$GNUPGHOME" && unset GNUPGHOME   # when done
```

Static Linux binaries build with the musl target:

```sh
rustup target add x86_64-unknown-linux-musl   # Debian/Ubuntu also need: apt install musl-tools
cargo build --release --target x86_64-unknown-linux-musl
```

For the plugin, `tern plugin link plugin` loads it from your checkout and
reloads it on every save, and `tern plugin types plugin` writes
`plugin/tern.d.luau` for luau-lsp.

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

### Release

1. Bump `version` in `Cargo.toml` and `plugin/plugin.toml` (CI fails when they
   differ), then commit and push to `main`.
2. In the Actions tab, run the **Release** workflow on `main` with the new
   tag, for example `v0.2.0`. Don't create the tag yourself.

The workflow checks the tag and both versions, builds the four binaries,
attests their provenance, and uploads them with `SHA256SUMS` to a draft
release. It then commits `plugin/pins.json` with the new hashes to `main`
through the GitHub API (signed by GitHub, so it shows as Verified), and
publishes the release, which creates the tag on that commit. The tag is
unsigned. The pins commit fails if `main` moved during the build; run the
workflow again. The tagged tree differs from the built one only in
`plugin/pins.json`.

## License

MIT. See [LICENSE](LICENSE).
