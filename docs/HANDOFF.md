# Handoff: where the work stands and how to finish it

This is the document to read first if you are picking the project up. It says what is built and tested, what has never touched real hardware or real data, and the order in which to close the gaps.

## The goal in one paragraph

A gym in Spain runs on two old Windows programs. **GymGest / "Fitness Line 2004"** (TBS Software, 1999) holds the member cards and a month-by-month payment grid. **CrossChex Standard 4.3** (Anviz) manages the card reader that opens the turnstile. Every month the owner checks the first program by hand for members who have not paid, then disables those members in the second. `sparta.exe` replaces both. The owner ticks a month as paid or blocks a member, and the program enables or disables that member on the Anviz terminal by itself. It also tracks debts, shows statistics and makes backups.

## Status at a glance

| Area | State |
|---|---|
| Member cards, payment grid, debts, statistics, search, filters | **Done**, unit tested, used on a 2000-member demo |
| Backups (encrypted database, zip, rotation, restore, folder picker) | **Done**, tested |
| CSV export, list-to-PDF, CSV member import with preview | **Done**, tested |
| Anviz TC_B driver, sync with dry run / queue / bulk confirmation | **Done against a simulator only.** Never talked to a real terminal |
| Phone intake (QR code, LAN upload page) and MCP server for Claude Desktop | **Done**, tested locally. Never used with a real phone or Claude Desktop |
| Spanish and English interface, replaceable logo, iOS-like design | **Done** |
| Release build, database encryption, activation | **Done** for Windows 10/11 x64 |
| **Import of the real GymGest data** | **Not started.** The file format is unknown |
| **Real terminal check** | **Not started.** Model, IP and behaviour are unknown |
| **Build for the gym computer** | **Unknown.** Its Windows version and bitness are not known |
| Deployment at the gym | Not done |

186 unit tests pass in debug and release (175 in `crates/sparta`, 11 in `crates/sparta-core`).

## Starting on a new computer at the gym

The likely setup: Ross takes a laptop (or another reasonably new PC) to the gym, installs Claude Code there and asks it to clone this repository. If that is you, do this before anything else.

### Check the machine you are on

- **This is not the old gym computer.** The old one, running GymGest and CrossChex, is probably too old for Claude Code and stays as it is. Work on the newer machine.
- It must reach the terminal. It should be on the same network as the turnstile, cabled or on the gym's Wi-Fi, or else the terminal's network cable can be plugged into this machine for the test. `ipconfig` shows the network you are on.
- You need internet for installs, and the gym connection or a phone hotspot is fine.

### Install what you need yourself

Install the tools yourself, one at a time, and tell Ross what each one is for. Windows will show an administrator prompt (UAC) for some of them, and Ross has to click "Yes". Ask him to watch the screen.

| Tool | Needed for | Install (winget; if an id is not found, use the official installer) |
|---|---|---|
| Git | cloning, commits | `winget install --id Git.Git -e` |
| Rust (rustup, MSVC toolchain) | building `sparta.exe` | `winget install --id Rustlang.Rustup -e`, then `rustup default stable-x86_64-pc-windows-msvc` |
| Visual Studio 2022 Build Tools (C++) | the MSVC linker | `winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| Strawberry Perl | building OpenSSL (under SQLCipher) | `winget install --id StrawberryPerl.StrawberryPerl -e` |
| Node.js LTS (optional) | only the scout's `tools/*.js` | `winget install --id OpenJS.NodeJS.LTS -e` |

Open a **new** PowerShell after installing, so that `PATH` is refreshed, and build from PowerShell, not Git Bash (see BUILD.md). The downloads add up to several GB, and the Build Tools take the longest. Then check with `cargo test`: all 186 tests should pass.

Ross may prefer not to install the build tools on Martin's machine. In that case, do the investigation here (old data, terminal, Windows version) and leave the building to Ross at home. Ask him which he wants.

### Ask the people for what only they can do

Ask for each of these when you get to it, in plain words, one at a time:

| What | Who | When |
|---|---|---|
| Click "Yes" on the Windows administrator prompts | Ross | while installing |
| Copy the old program folders from the old computer to this one (USB stick or a shared folder): GymGest / Fitness Line, CrossChex, and `Borland Shared` if it exists. They go into `run/import/` | Ross | before the importer |
| Tell you the old computer's Windows version: Start → type `winver`, plus *Settings → System → About* for 32/64-bit | Ross | early, it decides the build |
| Read the terminal's IP, port and device number from CrossChex settings, then **close CrossChex** | Ross or Martin | before `--gate-test` |
| Decide what to do with old unpaid months when importing, e.g. "everything before the switch-over month counts as paid" | Martin, through Ross | before applying the import |
| Hold a test card at the turnstile: blocked must not open, unblocked must open, and a fingerprint must still work afterwards | Ross or Martin, at the turnstile | the one-card test in ANVIZ.md |
| The exchange-service address and the 8-digit kit code (`node scout/tools/kit.js get <server> <code>`), or `SECRETS-martin-torno.md` from the USB stick | Ross | before using the scout tools or the mailbox (`MARTIN.md`) |
| The database key for the release build (`SPARTA_DB_KEY`), passed only as an environment variable | Ross | final build only |
| Confirm the dry-run report of the import before it is applied | Ross and Martin | before writing real data |

Do not ask for the key or the scout's secrets early: they are needed only for the steps named above.

### How the project gets here

Any way works: `git clone https://github.com/realmag777/martin-torno` (the repository is public, so no login is needed) or a zip that Ross hands over. If you got a zip without `.git`, run `git init` and commit the files unchanged as a **baseline** commit before touching anything. The way back depends on that baseline.

### Bringing the work back: a hand-back zip, no logins here

**Do not sign in to GitHub or any other account on this computer, and do not push.** The work travels back on a USB stick, or through the mailbox if it is set up (`MARTIN.md`): `node scout/tools/mail.js send <zip>`. Ross's own Claude Code reads it at home, merges it and publishes it, then you `git pull`.

Work in commits on a branch (for example `onsite-<date>`) as usual. When Ross says the session is over, or when he asks for it, build `handback/martin-torno-handback-<yyyy-mm-dd>.zip` with:

| Item | What |
|---|---|
| `changes.bundle` | `git bundle create changes.bundle <start>..<branch>`, where `<start>` is the commit you cloned, or your baseline commit if you started from a zip. It carries every commit exactly, but it opens only in a repository that has `<start>`. |
| `patches/` | `git format-patch -o patches <start>..<branch>`: the same commits as plain patch files. They are needed when you started from a zip, because the baseline commit exists only on this machine. Always include them. |
| `HANDBACK.md` | The report, in English: the start commit (`git rev-parse <start>`) and its tree (`git rev-parse <start>^{tree}`), whether you started from a clone or a zip, the branch name, how to apply the changes, what was done, what was verified and how, what was **not** verified, the decisions Martin or Ross made on site, open questions, and what to do next. |
| `facts/` | On-site findings that are neither code nor personal data: the Windows version and bitness of the old computer, the terminal model, firmware, IP, port and device number, the old database format with table and field names, and whether CrossChex is still needed. Remove member names and card numbers from anything you put here; `gate-report.txt` lists the people on the terminal, so summarise it instead of copying it. |
| `private/` | **Only if Ross asks for it**: real data he needs at home, such as a copy of the old program data or a database built by the import. Put a `README.txt` in it that says "real client data: never commit, never share, delete after use". |

Before zipping, check the bundle with `git bundle verify changes.bundle`. Make sure nothing outside `private/` contains real data (names, NIF, phones, cards) or secrets (the database key, the scout's keys). Tell Ross the zip's path and size, and what is in `private/` if it exists.

Instructions for Ross's Claude Code at home (repeat them in `HANDBACK.md`):

1. Copy the zip into `run/handback/` of the repository (git ignores `run/`) and unpack it there.
2. If the start commit is in the local history (the work started from a clone): `git fetch run/handback/<unpacked>/changes.bundle <branch>:<branch>`. If the work started from a zip, the bundle will not open (`lacks prerequisite commits`). In that case, find the repository commit with the same tree as the baseline (`git log --format="%H %T"`; `HANDBACK.md` gives the baseline tree id, from `git rev-parse <start>^{tree}`), create the branch there, and apply `git am run/handback/<unpacked>/patches/*.patch`. If no tree matches exactly, use the commit Ross zipped and `git am -3`.
3. `cargo test`, read `HANDBACK.md`, merge into `main` with `--no-ff`, and push only when Ross says so.
4. `private/` goes only to `run/import/` and never into git. `facts/` can go into `docs/` if it is useful.

## What blocks going live

Three unknowns, all of them to be resolved on site.

### 1. The gym computer

The gym's PC is old, and its Windows version and bitness are not known. `sparta.exe` as built today needs **Windows 10 or newer, 64-bit**, because current Rust supports nothing older on `x86_64-pc-windows-msvc`.

- **Windows 10/11, 64-bit:** the release build runs as is.
- **Windows 10, 32-bit:** build for `i686-pc-windows-msvc` (tier 1 target). Expect to fix a few things; this has never been tried.
- **Windows 7/8:** current Rust cannot target them. Options: the tier-3 target `x86_64-win7-windows-msvc` with nightly and `-Z build-std`, untried here and possibly painful with the vendored OpenSSL/SQLCipher; an old Rust toolchain from before Windows 7 support was dropped (1.77 or older), which means downgrading dependencies; or **run Sparta Gym on another, newer computer at the gym** that reaches the terminal over the network. The last one is the most realistic.

How to find out: on the gym PC, run `winver`, and look under *System* for the bitness. Or use the scout (below), which reports both together with a verdict.

### 2. The old data

The member list and payment history have to come over **once**. The format is unknown. A 1999 TBS program is most likely Paradox (`.DB`, `.PX`, `.MB`, `.Xnn`/`.Ynn` index files, located through the Borland Database Engine). It could also be dBase or Access.

What we know about the content, from the owner and from screenshots of the old program:

- The member number ("Nº Tarjeta", for example `1107`) is sometimes written at the **start of the surname field**: `1107 ROMA GIRBES`.
- **Paid months are free text**, not structured data. Notes like `2025 SALA FITNESS 35/<06<07<09` sit in "Observaciones", and the payment grid may also be partly filled.
- There is a **"blocked" checkbox** (1 = blocked). It must become `acceso_denegado = 1`, with `f_bloqueo` set.

Rules already decided:

- **The old member number becomes `members.id` ("Código").** The importer creates members with an explicit id. New members later continue after the highest id.
- **Debt counts from the join date (`f_alta`), with no lower bound.** A member imported with a 2019 join date and no payments becomes a debtor for every month since 2019. The importer therefore has to bring the payments over, or the owner has to decide what to do with old history (for example, mark everything before the switch-over month as paid). **Ask before deciding this.**
- Card numbers (`rfid_card`) link members to the terminal. If the old program does not hold them, take them from the terminal's user list (`Leer usuarios del torno`) and match by name **inside the one-time import**. Do not add a permanent pairing screen back: the owner removed it on purpose.
- Always produce a dry-run report first: counts, members that do not match, months that could not be read. Apply only after the owner has seen it.

The generic CSV importer (`crates/sparta/src/import/members.rs`) is the model to follow: it plans first, writes nothing in `plan`, and applies in one transaction. A GymGest importer is one more implementation of the `Importer` trait in `crates/sparta/src/import/mod.rs`. Put real data only under `run/import/` (ignored by git).

### 3. The Anviz terminal

The driver follows the manufacturer's *TC_B Communication Protocol* v2.5 and has only been tested against a simulator written from the same document. Read [ANVIZ.md](ANVIZ.md) before touching a real terminal. In short:

1. Get the terminal IP from CrossChex settings (the original task assumed `192.168.1.218:5010`, which is unconfirmed). Close CrossChex while testing.
2. `sparta.exe --gate-test` only reads. Its result is in `logs/gate-report.txt`: model, firmware, user list.
3. Keep `gate.enabled=false`, or `dry_run=true`, until one test card has been checked: disable it, try the card, enable it, try again. Check that fingerprints still work after that.

The way the program disables a user (moving it to **access group 0**, "normal close") comes from one sentence in the documentation. It is the main thing that can be wrong. Fallbacks are in ANVIZ.md.

## Suggested order of work

1. **Reconnaissance.** Find the Windows version of the gym PC, copy the old program folders (GymGest / Fitness Line, CrossChex, and `Borland Shared` if present) into `run/import/` on the development machine, and note the terminal IP from CrossChex. A USB stick is enough if someone is on site. If nobody can be, use the scout (below).
2. **GymGest importer.** Identify the format and read the tables (for Paradox, try a Rust or Python reader in a container, or export via ODBC on the old PC). Write the importer with a dry-run report, check the report with the owner, then apply it to a fresh database.
3. **Terminal.** Run `--gate-test` from a computer on the gym network, then do the one-card test. Adjust the driver if the model differs.
4. **Build for the target computer** (see "The gym computer" above), as a release build with the client's database key (see BUILD.md).
5. **Install** at the gym (`tools/INSTALL.txt`): activation code, backup folder, terminal IP, `gate.dry_run=true` for the first days, then `false`. CrossChex should no longer run at the same time.

## The scout (remote reconnaissance, optional)

`scout/` holds a small read-only tray program for the gym PC. It collects the Windows facts, a network and terminal probe, and copies of the old programs' data files. It seals them with RSA + AES and uploads them to a receiver (`scout/server`, plain Node.js under pm2), and repeats the same collection when asked. It never runs anything it is sent. Use it when nobody can be on site. If you are on site with a laptop, copying the folders by hand is simpler. See [../scout/README.md](../scout/README.md).

Status: built and tested end to end with fake data; not yet run on the gym PC. The receiver (exchange service) runs on Ross's server. Its address, tokens and the decryption key are **not** in this repository: they come in `SECRETS-martin-torno.md` (see `MARTIN.md`).

## Decisions already made (do not revisit without the owner)

- **Blocking is manual only.** The operator ticks "Acceso denegado", and the date is recorded. Payment does not unblock, and an unpaid month does not block by itself. Automatic blocking exists but is off (`billing.auto_block`).
- **One checkbox per month** in the payment grid. There is no quarterly or yearly logic. Double-click edits the amount.
- **One member number:** "Código" = `members.id`. "Nº Tarjeta", "Titular", "ID en dispositivo", "Domiciliado", IBAN, receipts and "otros" payments were removed from the screen, the database and the code. The owner asked that unused things be removed completely, not hidden.
- **Cards only.** A member is linked to the terminal only through "Tarjeta RFID". The reader's own user number (`members.device_user_id`) is internal, resolved from the card, and never shown or accepted from the API.
- **Only what the gym actually uses stays on screen.** Do not copy fields or buttons from the old program just because they existed.
- Undecided: whether "Profesión" and "Motivo de Alta" are needed (kept for now), and whether a "quit" button is needed (the program is stopped with Task Manager).
- **Demo data must add up.** Filters, cards and statistics must agree, because the owner records demo videos for the client.

## Things that are easy to get wrong

- **The database key.** It is compiled in from `SPARTA_DB_KEY` at release build time. **Every release for this client must use the same key**, or it will not open the client's database or backups. The key is not in this repository. Ask the owner, pass it only as an environment variable, and never write it to a file, a log, a commit or a report. Debug builds use the development key `1`. See BUILD.md.
- **Activation.** `sparta.exe` refuses to start (error 0x7A3) without an activation code for the machine. `sparta-activate.exe` prints the code; put it into `settings.json`. This is unrelated to the database key.
- **The schema is at version 7.** The baseline creates version 6, and migration 7 removed `device_users.source`. Further changes go into `MIGRATIONS` in `crates/sparta/src/db/schema.rs`. Databases from development builds 1–5 are refused on purpose.
- **Plain HTTP on 127.0.0.1 only.** The one exception is the LAN intake page, which has its own port and serves only the upload page.
- **Tests must not pop up windows** on the developer's screen. Debug builds log startup errors instead of showing a message box. In tests, do not listen on `0.0.0.0` (it triggers a firewall prompt).

## Where things are

| Path | What |
|---|---|
| `crates/sparta-core` | machine fingerprint and activation code |
| `crates/sparta-activate` | prints the activation code of this computer |
| `crates/sparta/src/db` | schema (baseline + migrations), members, payments, catalogs, audit |
| `crates/sparta/src/billing.rs`, `access.rs` | month states, debts, who may enter |
| `crates/sparta/src/gate` | `GateDriver`, Anviz TC_B protocol and driver, simulator, sync worker |
| `crates/sparta/src/import` | `Importer` trait, CSV/Excel reader, member import (**GymGest goes here**) |
| `crates/sparta/src/backup` | backups, rotation, restore |
| `crates/sparta/src/web` | axum API; the UI is embedded from `crates/sparta/ui` |
| `crates/sparta/src/mcp.rs` | MCP server for Claude Desktop (`--mcp`) |
| `crates/sparta/src/seed.rs` | demo database (`--seed-demo [N]`) |
| `crates/sparta/ui/es.json`, `en.json` | every interface text; Spanish is the base |
| `tools/` | MSVC build, release key check, delivery folder, icon |
| `scout/` | the reconnaissance tool and its receiver |
| `demo/` | sample exports of the fictional demo data |
| `run/`, `out/` | local stands and delivery output; **ignored by git**, real data lives only here |
