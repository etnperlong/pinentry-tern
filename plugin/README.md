# pinentry-tern Tern plugin

A settings block and a spawn hint for [pinentry-tern](https://github.com/etnperlong/pinentry-tern),
a GnuPG pinentry that asks for passphrases in a new Tern pane instead of a
GTK or curses dialog. Outside Tern the binary runs your previous pinentry.

## Install

```sh
tern plugin install github.com/etnperlong/pinentry-tern/plugin
```

Then run **pinentry-tern: Settings** from the command palette. The block
shows what the binary reports and installs it:

1. **Download vX.Y.Z** fetches the release asset for this machine into
   `~/.local/bin/pinentry-tern` and checks it against the SHA-256 pin in
   `pins.json` before replacing anything.
2. **Install** runs `pinentry-tern install -y`, which points
   `~/.gnupg/gpg-agent.conf` at the binary and reloads gpg-agent.
3. **Uninstall** removes that block from `gpg-agent.conf` and restores the
   previously active `pinentry-program` line.

The download never starts on its own: only the button (or `d` while the
block has focus) contacts the network.

## What it runs

| Command | When |
| --- | --- |
| `uname -sm` | Opening or refreshing the block, to pick the release target |
| `pinentry-tern status --json` | Opening, refreshing, and after install, uninstall or download |
| `pinentry-tern install -y` / `uninstall -y` | The matching button or key |
| `chmod 755` then `mv -f` | After a verified download, into `~/.local/bin` |

`pinentry-tern` itself is the program gpg-agent runs when it asks for a
passphrase.

## What it contacts

Only GitHub, and only when you click **Download**: the URL is
`https://github.com/etnperlong/pinentry-tern/releases/download/vX.Y.Z/`
followed by the asset name in `pins.json`. No telemetry, no other hosts.

## What it writes

- `~/.local/bin/pinentry-tern` — the downloaded binary (0755).
- `~/.local/bin/pinentry-tern.download` — the temporary file during a
  download, removed by the rename.
- `~/.gnupg/gpg-agent.conf` — only through `pinentry-tern install` or
  `uninstall`, which also keeps a one-time `gpg-agent.conf.pinentry-tern.bak`
  backup.

The plugin reads its own `pins.json`; it writes nothing else.

## Spawn hint

For every new shell pane the host half sets
`PINENTRY_USER_DATA=tern-pane:<pane id>`, unless the environment already has
a non-empty `PINENTRY_USER_DATA` of its own. gpg forwards the value to
gpg-agent, which passes it to the pinentry; the binary uses it only as a hint
for which pane to split beside.

## Requirements

Tern and GnuPG on Linux or macOS. Windows is not supported.
