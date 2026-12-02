# Build, release and installation

## Requirements (Windows)

- Rust with the `stable-x86_64-pc-windows-msvc` toolchain (rustup).
- Visual Studio Build Tools with "Desktop development with C++". The installer is at https://aka.ms/vs/17/release/vs_BuildTools.exe. Unattended install:

  ```powershell
  vs_BuildTools.exe --passive --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.22621
  ```

- **Strawberry Perl** (https://strawberryperl.com). OpenSSL, under SQLCipher, is built from source and needs it. It must come before any MSYS/Git perl in `PATH`, so **build from PowerShell or cmd, not from Git Bash**.

## Build and test

```powershell
cargo build
cargo test
```

Debug builds use the development database key `1`. To try the program:

1. Run `target\debug\sparta-activate.exe` and copy the code it prints.
2. Copy `settings.example.json` to `target\debug\settings.json` and put the code into `activation_code`.
3. Create a demo database and start the program on it:

   ```powershell
   target\debug\sparta.exe --seed-demo 2000
   target\debug\sparta.exe --demo
   ```

   The browser opens at `http://localhost:8777`.

`tools\build-msvc.ps1` is the same build for a machine **without internet**, where the toolchain and the vendored crates were placed by hand under `D:\rust-msvc`. With normal internet access you do not need it.

## The database key (important)

The database is fully encrypted (SQLCipher, AES-256). The key is read from the environment variable `SPARTA_DB_KEY` **at build time** and compiled into `sparta.exe`, masked so it cannot be read from the file. No key is stored next to the program.

- A release build without the variable fails on purpose.
- **Every release for the same client must use the same key.** A build with another key cannot open the client's database or backups (error 0x7B1).
- The key is not in this repository. Get it from the owner, set it only in the shell that runs the build, and never write it to a file, a script, a log, a commit or a report.

```powershell
$env:SPARTA_DB_KEY = "<client key>"; cargo build --release
powershell -ExecutionPolicy Bypass -File tools\check-key.ps1 target\release\sparta.exe target\release\sparta-activate.exe
powershell -ExecutionPolicy Bypass -File tools\make-out.ps1
```

`check-key.ps1` fails if a readable piece of the key ends up in an exe. `make-out.ps1` builds `out\SpartaGym\` (both exe files, a `settings.json` template, `assets\logo.svg` and `INSTALL.txt`) and `out\SpartaGym-<version>.zip`.

Do not hand out the `target\` folder: an intermediate file there holds the masked key.

## Other targets

- **32-bit Windows 10:** `rustup target add i686-pc-windows-msvc`, then `cargo build --release --target i686-pc-windows-msvc`. Untried. `.cargo/config.toml` sets a static CRT only for x86_64; add the same `rustflags` for i686.
- **Windows 7/8:** not supported by current Rust on the normal targets. See "The gym computer" in HANDOFF.md.

The static CRT (`.cargo/config.toml`) lets the exe start on a clean Windows without the Visual C++ redistributable.

## Command line

| Switch | Does |
|---|---|
| `--seed-demo [N]` | create `data\demo.db` with N fictional members (default 60) and exit |
| `--demo` | work on the demo database (`data\demo.db`, `photos-demo`, `docs-demo`) |
| `--no-browser` | do not open the browser |
| `--gate-test` | read the terminal (IP and port from settings), write `logs\gate-report.txt`, exit |
| `--gate-sim <port>` | run the built-in Anviz terminal simulator |
| `--mcp` | MCP server on stdin/stdout for Claude Desktop; needs the program running |

## Startup error codes

| Code | Cause |
|---|---|
| 0x7A3 | no activation code, or it belongs to another computer |
| 0x7B1 | the database does not open with the compiled-in key |
| 0x7C1 | port in use |
| 0x7C2 | `settings.json` is not valid JSON |
| 0x7C3 | cannot create the folders next to the exe |
| 0x7C4 | the local server did not start |

The technical cause is always written to `logs\sparta.log`.

## settings.json

All fields have defaults. Template: `settings.example.json`.

- `activation_code` — from `sparta-activate.exe`.
- `port` (8777), `autostart`, `open_browser_on_start`, `gym_name`, `logo_path` (`assets/logo.svg`), `currency`.
- `billing`:
  - `grace_days`;
  - `auto_block` (false: blocking is manual) and `lookback_months`, used only with auto-block.
- `backup`:
  - `dirs`, `hour`, `keep_daily`, `keep_monthly`;
  - `password` (zip encryption, settable only in the file).

  The program writes `dirs` and the schedule itself when they are changed in `Ajustes → Copias de seguridad`.
- `gate`:
  - `enabled`, `dry_run`, `driver`;
  - `ip`, `port`, `device_id`, `comm_password`;
  - `timeout_ms`, `sync_interval_min`.

  See ANVIZ.md.
- `intake`: `lan_upload_enabled`, `lan_port` (8778), `lan_bind`. This is the phone upload page.
- `mcp.enabled` — Claude Desktop integration (`claude_desktop_config.json` → `"command": "C:\\SpartaGym\\sparta.exe", "args": ["--mcp"]`). Its tools: `search_member`, `get_member`, `create_member`, `update_member`, `attach_photo`, `list_pending_intakes`, `get_intake_images`, `mark_payment`, `list_debtors`. It cannot delete members or change access.

## Installation at the gym

See `tools/INSTALL.txt`, which is copied into the delivery folder.
