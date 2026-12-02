# Specification (current)

This is the original task brought up to date with the owner's later decisions. Where the two differ, this file wins. HANDOFF.md lists the decisions in short.

## Context

A small gym in Spain runs on two old Windows programs:

1. **GymGest / "Fitness Line 2004"** (TBS Software, 1999): member cards and a monthly payment grid, both filled in by hand.
2. **CrossChex Standard 4.3** (Anviz): manages the card/fingerprint reader at the entrance.

Every month the owner checks the first program for members who have not paid, then disables them in the second. There are no statistics. The goal is one program in which the owner marks payments and blocks members, and everything else follows by itself: access on the terminal, debts, statistics, backups.

## Stack and packaging

- Rust, one `sparta.exe` for Windows 10 x64. No installer and no runtimes are needed.
- axum + tokio, listening on `127.0.0.1:<port>` only. The HTML/CSS/JS interface is embedded (rust-embed) and works offline: no CDNs, no external fonts.
- SQLite through SQLCipher: the whole database is encrypted, with the key compiled in (see BUILD.md).
- Code comments in English. The interface is Spanish, with English as an option, and every text lives in `ui/es.json` / `ui/en.json`.
- Everything sits next to the exe and moves by copying the folder: `settings.json`, `data/gym.db`, `photos/`, `docs/`, `logs/` (rotated), `assets/logo.svg`.

## Startup

- Optional autostart (HKCU Run), opening the browser, a single instance (a second start only opens the browser), and no console window.
- **Activation:** the machine id is built from MachineGuid, the motherboard serial and the system disk serial. The code has the form `XXXX-XXXX-XXXX-XXXX` (three 4-hex blocks plus a check block) and is accepted when 2 of the 3 parts match. `sparta-activate.exe` prints it. A missing or wrong code shows "Error 0x7A3. No se puede iniciar el programa." and the program exits.

## Member card

On screen, in this order:

- **Header:** Activo; Acceso denegado (with the blocking date); photo.
- **Datos Socio:** Código (the only member number, `members.id`); NIF; F. de Alta; Nombre; Apellidos; Tlf; Teléfono 2; EMail.
- **Más Datos:** F. nac. with computed age; Sexo; Profesión (list, extendable); Dirección; Población; Provincia; C.P.; Motivo de Alta (list, extendable; kept for future statistics).
- **Cuotas:** Cuota (tariff with price); Día Pago (1–28: the day the month's fee is due); Precios personalizados with a personal price; Observaciones.
- **Torno row:** Tarjeta RFID (the only link to the terminal); Documentos (scans, shown as thumbnails).

Removed on purpose, and not to be added back: Nº Tarjeta, Id, Forma pago (quarterly, yearly), Domiciliado, Titular, Texto Recibo, the bank account / IBAN, Ent. Recep., Cuota Pendiente, ID en dispositivo, Estado en torno, and the Vincular/Desvincular buttons.

## Payments

- A grid of 12 months for one year, with a year switcher. **One checkbox per month**: a click marks the month paid at the tariff price, and a second click clears it. Double-click or Enter edits the amount. An amount below the price counts as partial, and the rest counts as debt.
- The database keeps one row per member and month (`payments`: member_id, year, month, amount_cents). Every change goes into `audit_log` (who, when, before, after).
- Buttons: Guardar cambios, Cancelar cambios, Mostrar deuda (unpaid months and the total).
- Month states: paid, partial, pending, upcoming, not applicable (before F. de Alta or after leaving). Debt is counted from F. de Alta with no lower bound. A member without F. de Alta owes only the current month. Before Día Pago the current month is not debt. In the week before it, the member appears under "Pago próximo".

## Access

- Entry is allowed when **Activo** is ticked and **Acceso denegado** is not.
- **Blocking is manual.** The operator blocks and unblocks; paying does not unblock. Automatic blocking for overdue months exists but is off (`billing.auto_block`, with `grace_days` and `lookback_months`).
- The access state is recomputed on any change, at startup, by timer and at midnight. The sync worker pushes it to the terminal (ANVIZ.md).

## Main screen (from 1366×768, no horizontal scroll)

- **Top bar:** gym name and logo; members, collected this month, pending, debtors, blocked; terminal indicator; backup indicator; settings.
- **Left:** search (`/`; by name, number, NIF, phone, card); filters Todos / Deudores / Bloqueados / Bajas / Pago próximo; a virtualized list (2000 members are fine); "+ Nuevo socio"; a printer button that saves the current list (filter plus search) as a PDF.
- **Right:** the card with the payment grid, Ctrl+S to save, a warning about unsaved changes.
- **Statistics** in place of the card: revenue by month, new members and members who left, expected against collected this month, unpaid fees by month (a click opens the list), debtors.
- **Keyboard:** `/`, arrow keys, Enter, Ctrl+S, Esc.

## Photos and documents

Upload or take with the webcam. Photos are resized to 600 px, JPEG quality 85, and saved as `photos/<id>.jpg`. Documents go to `docs/<id>/<timestamp>.jpg`.

## Backups

- Daily at `backup.hour`, or with "Copia ahora". A zip holds a `VACUUM INTO` snapshot (still encrypted), an encrypted JSON export, photos and docs. With `backup.password` the zip itself is AES-256 encrypted.
- Atomic `.tmp` → `.zip` writes into every folder in `backup.dirs`. The folders are chosen in the program, which writes them to settings.json.
- Rotation: the last `keep_daily` daily copies plus one per month for `keep_monthly` months.
- Indicator: orange when no folder is set, red when a folder is invalid or the last copy is more than 2 days old, green otherwise.
- Restore from a file makes a safety copy first.

## Import and export

- **Import** (one-time, at the switch-over): members from CSV/Excel with column mapping and a preview before anything is written. The old member number becomes Código, and members are matched by Código, then by NIF. **A dedicated GymGest importer is still to be written** (HANDOFF.md).
- **Export:** members (all, active, debtors, blocked, left) and one year of payments as Excel-friendly CSV (`;`, decimal comma, UTF-8 BOM); the whole database as JSON; the list on screen as a PDF.

## Terminal

See ANVIZ.md: a `GateDriver` trait with the `anviz_tcp` driver, dry run by default, a snapshot before the first change, confirmation for 5 or more changes, an offline queue, an event log, and the `--gate-test` report.

## Phone intake and MCP

- `intake.lan_upload_enabled`: a QR code points to a one-time page (15-minute token) on `lan_port`. The phone sends a photo of the member and of the paper form, which lands under "Altas pendientes". The operator fills in the card next to the form photo.
- `sparta.exe --mcp`: a stdio MCP server for Claude Desktop that talks to the running program through its local API. Tools: search, get, create and update a member; attach a photo; list and read pending intakes; mark a payment; list debtors. It cannot delete members or change access. Everything it does is audited as `mcp`.

## Demo data

`--seed-demo [N]` creates a coherent fictional gym: blocked members really owe 2–3 months, and nobody unblocked owes two months or more. Filters, cards and statistics agree on any date. Real client data never goes into git.
