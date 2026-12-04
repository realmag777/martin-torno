# Scout: remote reconnaissance of the gym computer

The gym computer is old and cannot run Claude Code, and the owner is not technical. The scout lets the migration be prepared without anyone on site. The owner starts it **once**. It sits in the notification area, collects what is needed, encrypts it and uploads it to a receiver. If more is needed, the developer raises a round number on the receiver, and the scout repeats the same collection by itself.

If you are on site with a laptop, you do not need the scout: copy the old program folders by hand and read the Windows version with `winver`.

## What it collects (read-only, it changes nothing)

- **Windows:** version, build, bitness, .NET versions, and a direct verdict on whether the current `sparta.exe` will run there.
- **Network and terminal:** `ipconfig /all`, `arp -a`, `route print`, and three `netstat -ano` snapshots 15 s apart, which show CrossChex's connection to the terminal. It also opens and closes a TCP connection to port 5010 on every neighbour, sending nothing, to find the terminal (`probe.txt`).
- **Where the data lives:** installed programs, ODBC and BDE (Paradox) settings, serial ports, USB devices, top-level folders of the fixed drives, and the file names (only names) on desktops.
- **Data files** from folders named like GymGest / Fitness Line / Anviz / CrossChex / Borland Shared: databases, indexes, settings. It also follows paths found in ODBC/BDE settings and looks in each profile's VirtualStore. Executables and photos are not copied. Limits: 600 MB per file, 1.8 GB in all.

It receives only a round number from the receiver. **It never receives or runs commands.** The receiver's owner side (list, download, ask for another round) needs a separate owner token that is never put into the scout. It stops by itself after 14 days, and the tray menu has "Salir".

## Security

The archive is sealed on the gym computer: RSA-2048 (OAEP) wraps random AES-256-CBC and HMAC-SHA256 keys. Only the private key opens it; it stays with the developer (`run/scout/private.pem`, not in git). The receiver and anything on the way see only ciphertext. Transport is plain HTTP by IP, because old Windows with .NET 3.5 often cannot negotiate current TLS.

## Files

| Path | What |
|---|---|
| `src/*.cs` | the scout (C#, compiled with the compilers built into Windows) |
| `build.ps1` | builds `out/Scout/SpartaScout.exe` (.NET 4: Windows 8–11) and `SpartaScout-Win7.exe` (.NET 3.5: XP–7) |
| `server/` | the receiver: plain Node.js, no dependencies, runs under pm2 |
| `tools/keygen.js` | creates the RSA pair under `run/scout/` (once) |
| `tools/kit.js` | moves the secrets to a new computer with an 8-digit code instead of a file (`publish` at home, `get` on the new computer) |
| `tools/mail.js` | mailbox between the home and gym Claude Code sessions: `send`, `read`, `watch`, `status` (see `MARTIN.md`) |
| `tools/common.js`, `tools/sealbox.js` | shared config/HTTP helpers and the seal/open crypto (same format as the scout) |
| `tools/pull.js` | fetches uploads (over HTTP with the owner token, or over SSH on the server owner's own computer), verifies the HMAC, decrypts, unpacks into `run/import/scout/<machine>/` |

## Setup

1. Deploy the receiver on a server: copy `scout/server/` to `/opt/sparta-scout` and create `.env` there:

   ```
   PORT=9020
   HOST=0.0.0.0
   UPLOAD_TOKEN=<random, 32+ chars>
   OWNER_TOKEN=<another random, 32+ chars>
   ```

   Then run `pm2 start ecosystem.config.js && pm2 save` and open the port in the firewall.
2. On the development computer, create `run/scout/`:
   - `upload-token.txt` — the same token;
   - `config.json` — `{ "server": "http://<server>:9020", "ownerToken": "<OWNER_TOKEN>" }`. On the server owner's computer `sshHost`, `sshKey` and `remoteDir` may be used instead of `ownerToken`.

   On another computer (for example a laptop at the gym) all of `run/scout/` comes from `SECRETS-martin-torno.md`, which Ross brings on a USB stick; see `MARTIN.md`.
3. Run `node scout/tools/keygen.js` once. It never overwrites an existing private key.
4. Build: `powershell -ExecutionPolicy Bypass -File scout\build.ps1`. This generates `scout/src/Secrets.cs`, which is ignored by git.

## Use

Send the owner `SpartaScout.exe`, or `SpartaScout-Win7.exe` if Windows says .NET Framework is missing. The exe is unsigned, so Windows SmartScreen may show "Windows protegió su PC": "Más información" → "Ejecutar de todas formas". Message to the owner, in Spanish:

> Hola Martín: te mando un programa pequeño para preparar el programa nuevo del gimnasio. Descárgalo y haz doble clic. Si sale una ventana azul de Windows, pulsa «Más información» y «Ejecutar de todas formas». El programa se queda junto al reloj (abajo a la derecha) y trabaja solo; no hace falta tocar nada más. No cambia nada en el ordenador. ¡Gracias!

Then, from the repository:

```bash
node scout/tools/pull.js            # fetch, verify, decrypt, unpack
node scout/tools/pull.js --again    # ask the scout for one more collection
```

The scout sees a raised round within about 3 minutes. With `ownerToken` in `config.json` no login is needed; in SSH mode load the SSH key into ssh-agent first.

When the migration is over: `pm2 delete sparta-scout && pm2 save`, and close the port.

## State

Tested on the development machine: both builds end to end with fake GymGest/CrossChex folders, where all data files matched by sha256 and nothing else was copied; tray mode, with one upload at start and exactly one more after a round bump; and the real path through a deployed receiver and `pull.js`. **Not yet run on the gym computer.** The scout's own HTTP upload to the remote server was checked only on a local receiver, because the development sandbox gave the exe no outbound network.

Test switches: `--once` (collect, send, exit), `--quiet`, `--server <url>`, `--root <folder>` (search only there), `--poll <seconds>`.
