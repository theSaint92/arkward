# Arkward protocol notes

What the Arkward app reads, and the layouts it relies on. The website's server-side decoder must
follow the same layouts. Everything here comes from loopback captures of LOA Logs' `nineveh` process
(December 2026) and was checked against the game.

## 1. Source: nineveh IPC

- `nineveh.exe` is LOA Logs' closed-source capture process. It decrypts game traffic and serves it on a
  local TCP port. LOA Logs hard-codes `127.0.0.1:6971` and starts it with `--ipc-port 6971`.
- **nineveh accepts only one IPC client** ("Rejecting IPC client connection: another client is already
  connected"), and that's LOA Logs. So **Arkward never connects to nineveh.** It captures, with Npcap
  on the loopback adapter, the packets nineveh sends to LOA Logs and rebuilds the stream itself
  (`arkward-core`'s `tap`: TCP reassembly per connection, then finding a message start when it joins
  mid-stream, and again after lost packets). Capturing is receive-only.
- Clients send a handshake listing which packets they want, as `notify` (copies) or `modify` (packets
  held until the client answers). Recorded here for reference; Arkward doesn't send it (see above). If
  nineveh ever accepts more clients, Arkward would use only `notify`, with an empty `modify` list.
- Handshake, from a capture of LOA Logs starting (it asks to hold three packet types):

  ```
  LOA Logs:  00 | 01 00 | 00 | 03 00 | 1f 18  b3 75  17 c0
             tag  notify  modify count  three u16 LE opcodes, sorted
             Handshake all  include
  notify-only: 00 | 01 00 | 00 | 00 00                      (modify: none; not sent today)
  nineveh:   00            HandshakeAck
             01 00         Connected, no game connections
  ```

  Server message tags: `00` HandshakeAck, `01` Connected, `02` NewConnection, `03` ConnectionClosed,
  `04` PacketReceived (the tag order matches LOA Logs' `IPCServerToClientMessage` handling).

### Framing

```
u32 LE length | payload (length bytes)
```

The payload starts with nineveh's own header (connection id, direction, ...; not decoded yet),
followed by the game packet. In captured messages the game packet's record count started at byte 21.
Arkward does not depend on that offset: see [Detection](#4-detection).

## 2. Completed steps (sent at character login)

Sent about one second after entering the world, in chunks of up to 1000 records. A chunk with fewer than
1000 records is the last one.

```
u16 count
count × 14-byte record, fields in a patch-dependent order:
    client 20261216_353:          [ u32 achievement_id | 6-byte packed date | 2 bytes 0 | u8 step | u8 1 ]
    client 20261211_350 and before: [ u32 achievement_id | u8 1 | u8 step | 6-byte packed date | 2 bytes 0 ]
1 unknown trailing byte (observed)
```

Patches reorder the fields of a record (see [Field order](#field-order)).

One record per **completed step**. Achievement ids are the same as lostarkcodex ids.

### Packed date

```
u16 LE: year (low 12 bits) | month (high 4 bits)
u32 LE: day (bits 0-4) | hour (5-9) | minute (10-15) | second (16-21) | millisecond (22-31)
```

Time zone unknown so far.

## 3. Progress counters (sent just before the completed steps)

```
u16 count
count × entry, fields in a patch-dependent order:
    client 20261216_353:          [ u8 step | u32 achievement_id | u16 n | n × u32 values | u64 owner ]
    client 20261211_350 and before: [ u32 achievement_id | u64 owner | u16 n | n × u32 values | u8 step ]
3-byte footer (observed: 00 00 01)
```

- One entry per **step not completed yet**. Later steps repeat the same counter.
- `values` has one counter per requirement of the step, in codex order (e.g. 5 skills to use 100 times:
  `[100, 100, 100, 0, 100]`). Finished requirements show exactly their target.
- `owner` is the same in every entry: probably the roster id (unconfirmed). Achievements are per roster.

### Field order

The client update of 2026-12-16 (build 350 to 353) kept every field but changed their order in both
messages. The parsers therefore try the known orders first (newest first), then every other order
of the four fields. An unknown order only counts for a message with at least 16 records, because
short unrelated messages can fit some order by chance. A new order that turns up this way should be
added to the known lists in `achievements.rs`.

## 4. Detection

Packet type numbers are reshuffled every major patch, so Arkward finds these messages **by shape**: for
each offset in the first 64 bytes of a payload it tries the strict parsers above, and accepts the payload
only if every record is well-formed and the records consume the payload exactly (up to 4 trailing bytes).
See `crates/arkward-core/src/detect.rs`. On real captures this finds exactly the 5 achievement messages
among 1500+ others, with no false matches.

## Character name (world entry)

Shortly before the achievement messages, on entering the world, the game sends a message (about
1.5 KB) that holds the roster's owner number (the same u64 as in the progress message) and exactly
one character name: `u16 LE length in characters | UTF-16LE`. Names follow the game's rule: a capital
letter, then lower-case letters, 2 to 16 in all. Its offset moves between patches, so Arkward looks
for that shape: the newest message with one such name and the owner number, at most two minutes
before the login. Messages with several names (the character-select list) or without the owner
number (chat, other players) are skipped. The owner number is the same for every character of a
roster: confirmed with two characters of one roster.

## 5. Upload

One upload per character login, `POST https://arkward.lol/api/upload` with the device token
(`Authorization: Bearer …`): the raw payloads of the matching messages, base64, exactly as nineveh
delivered them, plus the login time, the app version and the roster's owner number. The server decodes
them itself; what the app decoded is only for its own display.

A PC gets its device token by pairing: `POST /api/pair/start` returns a short code (shown in the app
and on the approval page) and a long secret (kept by the app); the app polls `POST /api/pair/poll` with
the secret until the player approves the code on arkward.lol. `POST /api/device/unpair` and
`POST /api/roster/delete` undo pairing and a roster's upload.
