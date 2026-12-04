# The Anviz terminal

## What the program does with it

The program keeps a wanted state for every member: allowed or blocked. A sync worker brings the terminal to that state. It runs on start, right after any change to a card or payment, and every `gate.sync_interval_min` minutes.

Code: `crates/sparta/src/gate/`.

- `mod.rs` holds the `GateDriver` trait: `connect`, `device_info`, `list_users`, `set_user_enabled`, `add_user`, `test_connection`. The driver is chosen with `gate.driver`; today there is only `anviz_tcp`.
- `protocol.rs` covers TC_B frames: `A5 | CH(4) | CMD | LEN(2) | DATA | CRC16`. The reply is `ACK = CMD + 0x80` with a `RET` code. User records come in four layouts, depending on the platform: 30 or 40 bytes (command 0x72), 84 bytes (0x22) and 27 bytes (0x42). The driver detects which one the terminal uses.
- `anviz.rs` is the TCP driver.
- `sim.rs` is a terminal simulator, started with `sparta.exe --gate-sim <port>`. It is used by the tests and for demonstrations.
- `sync.rs` is the worker: dry run, queue, bulk confirmation and the event log.

Source of the protocol: the manufacturer's *TC_B Communication Protocol User Manual* v2.5. A copy of the PDF is in the `dev/` folder of https://github.com/WhiteaglePT/node-anviz. https://github.com/Monits/Anviz-Protocol is another reference.

## How a member is disabled

**The user is moved to access group 0.** The documentation of commands 0x52/0x53 says "the group 0/1 is a normal close/normal open group". Groups 2–16 are tied to time zones.

The driver reads the user record, changes only the group byte and uploads the record back (0x73, 0x23 or 0x43, depending on the platform). The card number, name and other bytes stay as they were, and fingerprint templates are stored separately and not touched. On enable, the group the user had before is restored: it is remembered in `device_users.restore_group`, and group 1 is used if it is unknown.

Why this method:

- the protocol has no "disabled" flag;
- deleting the user (0x4C) would erase the card and fingerprints;
- a group with empty time zones would also work, but it means changing the terminal's time-zone setup.

## Safety rails

- `gate.dry_run=true` (the default): nothing is sent. The program logs what it would do and shows "Modo prueba".
- Before the first real change, the terminal's user list is saved to `logs/gate-snapshot-<timestamp>.json`. If that file cannot be written, nothing is changed.
- The driver reads the actual state first and sends only the differences.
- **Five or more changes at once wait for "Aplicar"** in `Ajustes → Torno`.
- If the terminal is offline, changes stay queued. The queue is the difference between the wanted and the confirmed state, kept in the database, so it survives a restart and never replays outdated commands.
- Every command goes to the `gate_events` table, and the last 60 are shown in the settings.

## Linking members to terminal users

The gym uses **cards only**. A member's `rfid_card` is looked up in `device_users` (the terminal's user list, refreshed with "Leer usuarios del torno" and on every sync). The matching reader user becomes `members.device_user_id`. A card the terminal learns later is linked on the next sync (`link_by_card`). A member without a card has no link, and the program cannot block them.

## If the terminal is not on the network

The driver uses TCP only. If CrossChex reaches the terminal through RS485, RS232 or USB, there are three options, best first: enable the terminal's Ethernet port in its menu; add a serial-to-Ethernet converter; or add a serial transport to the driver. The TC_B frames are the same on a serial line, but `sparta.exe` would then have to run on the PC the cable is plugged into. See `MARTIN.md`.

## Checklist for the first contact with a real terminal

**Nothing here has been verified on hardware.** The simulator only shows that the driver, the sync worker and the document agree with each other.

1. Close CrossChex. Two programs talking to the terminal at once may interfere.
2. Put the terminal IP into `settings.json` (`gate.ip`, `gate.port`, usually 5010) and run `sparta.exe --gate-test`. Read `logs/gate-report.txt`: model, firmware, users. If it fails:
   - try `gate.device_id: 0`, which all devices answer according to the document;
   - check `gate.comm_password`: command 0x04 is not available on every platform;
   - check the IP and the firewall. The scout's `probe.txt` lists every address that answers on 5010.
3. Check the names in the report. Unicode names (40- and 84-byte records) are decoded as UTF-16 big-endian, which the document does not specify. Wrong names do not affect blocking.
4. **One-card test**, with `enabled=true` and `dry_run=false`, on a single member whose card you hold: block in the program, wait for the sync, try the card. Then unblock and try again.
5. **Fingerprints:** after a block and unblock, check that the user's fingerprint still opens. The document requires the fingerprint status to be sent as zero on upload; the simulator assumes the terminal keeps the templates.
6. Only then set `dry_run=false` for everybody. Expect the first real sync to ask for confirmation, since it changes 5 or more users.

## If group 0 does not block on this model

1. A group whose time zones are all empty. This needs a one-time setup of the time zones on the terminal (commands 0x54–0x57 in the document).
2. As a last resort: download the user's fingerprint templates and card, delete the user, and upload them again on enable. This is complex and risky.

Find out what CrossChex's own "Deshabilitar" button does on this model: watch the user record before and after (the scout's netstat snapshots show CrossChex's connections). Copy that behaviour.

## Not implemented on purpose

- `add_user` exists in the driver and is tested on the simulator, but the interface has no button for it. Do not let the program create users on a real terminal before that has been verified.
- The bulk-confirmation threshold (5) is a constant in `sync.rs`, not a setting.
