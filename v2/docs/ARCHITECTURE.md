# Linkable 2 architecture

Linkable 2 does three things between one Linux PC and Android phones on the same LAN:
**notifications** (phone → PC), **files** (both ways) and **shared terminals** (PC → phone).
It shares no code, protocol or data with Linkable 1. Do not read or copy version 1.

`docs/PROTOCOL.md` is the contract. `docs/UX.md` is how it must feel.

## PC (`desktop/`, Rust workspace)

| crate | what it is | may depend on |
|---|---|---|
| `lk-proto` | message types, framing, pairing code, ids, paths. No I/O beyond framing. | serde only |
| `lk-term` | terminal host process, local viewer, output filter, screen snapshots, activity detection | `lk-proto` |
| `lk-daemon` | identity, TLS server, pairing, discovery, sessions, notifications, files, local socket | `lk-proto` |
| `lk-cli` | the `linkable` program | all of the above |
| `lk-app` | the `linkable-app` GTK4/libadwaita window | `lk-proto` |
| `lk-testphone` | a scripted fake phone for tests, never shipped | `lk-proto` |

Processes:

```
linkable (in your terminal) ──unix──► host (one per terminal: owns the PTY + screen state)
                                         ▲
linkable daemon (systemd user service) ──┘ unix, one connection per phone viewer
      ▲ unix (state + commands)      ▲ TLS over the LAN
linkable-app (window)              phone
```

- The host is separate so that terminals survive a daemon restart or update and inherit the
  environment, limits and permissions of the terminal they came from (so `sudo` works).
- The window is only a view of `AppState`. Closing it stops nothing.
- Dependencies stay few: tokio, rustls (ring), rcgen, mdns-sd, zbus, serde, alacritty_terminal, nix, gtk4/libadwaita.

## Phone (`android/`, Kotlin)

| module | what it is |
|---|---|
| `:core` | pure Kotlin/JVM, no Android imports: protocol, pairing, sessions and reconnects, notification freshness, transfers, terminal client. Tested on the JVM, also against the real Rust daemon. |
| `:app` | Android parts: Keystore identity, NSD, services, notification listener, MediaStore, share menu, and the Compose UI |

- `applicationId = dev.linkable.app`, minSdk 29 (Android 10), compileSdk 37.1, targetSdk 36.
- Terminal display: `org.connectbot:termlib` (Apache-2.0) as a display only (`keyboardEnabled = false`);
  our own input view gives Gboard suggestions, glide and voice typing.
- Dependency injection by hand (`AppGraph`), state as `StateFlow`, no database.

## Rules for all code
- Security-relevant checks fail closed. Everything from the network is untrusted: bound sizes, counts and time.
- Never log or store notification text, terminal content, typed input, file contents, keys or pairing codes.
- No `unwrap`/`expect`/`!!` on anything that depends on input or the outside world.
- Small files with one job each. A comment explains why, not what.
- User-visible text is plain, short English and lives in one place per app (`strings.xml`, `strings.rs`).
- Every behaviour in PROTOCOL.md has a test. Tests are fast, need no network beyond loopback, and leave nothing behind.
