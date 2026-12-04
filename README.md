# Sparta Gym (martin-torno)

Member and payment management for a small gym, with automatic control of the Anviz card reader at the entrance. It is one Windows program, `sparta.exe`, written in Rust. The interface runs in the browser at `http://localhost:8777`, and the data sits in an encrypted SQLite database next to the exe.

It replaces two old programs the gym uses today: GymGest / "Fitness Line 2004" for members and payments, and CrossChex Standard for the turnstile reader. The owner marks a month as paid or blocks a member, and the program enables or disables that member on the terminal by itself.

## Status

The program is feature-complete and tested on demo data. **It has not met the real world yet:**

- it has never talked to the real Anviz terminal; the driver is tested against a simulator only;
- the old GymGest data has not been imported, because its file format is still unknown;
- the gym computer's Windows version is unknown, and the current build needs Windows 10/11 x64.

**If you are continuing this work, read [MARTIN.md](MARTIN.md) for the real-world situation, then [docs/HANDOFF.md](docs/HANDOFF.md).** For Claude Code on a fresh computer, it lists what to install yourself and what to ask the people for.

## Documents

| File | What |
|---|---|
| [docs/HANDOFF.md](docs/HANDOFF.md) | status, open problems, decisions, the order to finish |
| [docs/SPEC.md](docs/SPEC.md) | what the program must do, as currently agreed |
| [docs/ANVIZ.md](docs/ANVIZ.md) | the terminal: protocol, how members are disabled, on-site checklist |
| [docs/BUILD.md](docs/BUILD.md) | build, database key, release, settings, error codes |
| [tools/INSTALL.txt](tools/INSTALL.txt) | installation at the gym |
| [scout/README.md](scout/README.md) | read-only remote reconnaissance tool for the gym computer |
| [demo/README.md](demo/README.md) | fictional demo data and how to try the program |
| [CLAUDE.md](CLAUDE.md) | working rules for Claude Code in this repository |

## Try it

On Windows with Rust, Visual Studio Build Tools (C++) and Strawberry Perl (details in BUILD.md):

```powershell
cargo build
target\debug\sparta-activate.exe
```

Copy `settings.example.json` to `target\debug\settings.json` and paste the printed code into `activation_code`. Then:

```powershell
target\debug\sparta.exe --seed-demo 2000
target\debug\sparta.exe --demo
```

The `--seed-demo` step creates 2000 fictional members; `--demo` starts the program on them. The Anviz simulator lets you see the turnstile part without hardware: `sparta.exe --gate-sim 5010`, with `gate.ip` set to `127.0.0.1`.

## Layout

```
crates/sparta-core      machine fingerprint, activation code
crates/sparta-activate  prints the activation code of this computer
crates/sparta           the program: server, database, terminal, interface (ui/)
tools/                  build, key check, delivery folder, icon
scout/                  reconnaissance tool + receiver
demo/                   sample exports of the fictional demo gym
docs/                   documentation
```

Interface languages: Spanish (base) and English. Every text is in `crates/sparta/ui/es.json` and `en.json`.
