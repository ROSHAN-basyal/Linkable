# Linkable 2 wire protocol ("LK2")

This file is the contract between the PC and the phone. Code on either side follows it exactly.
If it is unclear or wrong, say so and change it here first; never work around it silently.

Words: **PC** = the Linux computer running `linkable daemon`. **Phone** = the Android app.
**Host** = the small process that owns one shared terminal on the PC.

## 1. Connection

- The PC listens on TCP (default port **47820**, or a free port if that is taken; mDNS carries the real one).
  The phone always connects to the PC. The PC never connects to the phone.
- **TLS 1.3 only**, ALPN `linkable/2`, certificates on both sides. No older TLS, no plaintext, no 0-RTT.
- Each device has one long-lived **P-256** key and a self-signed certificate for it.
  `device_id` = lowercase hex SHA-256 of the certificate's SubjectPublicKeyInfo DER (`spki`). 64 characters.
- Trust is by pinned `spki` only. Names, dates and issuers in certificates are ignored.
  The handshake signature must still be verified for real on both sides.
- **PC side:** the TLS layer accepts any client certificate whose handshake signature is valid. The
  application then looks up its `device_id`. Unknown devices may only use the `pair` role, and only
  while pairing is open. Anything else gets `error{code:"not_paired"}` and is closed.
- **Phone side:** for a paired PC, the handshake fails unless the server `spki` is the pinned one.
  Only the `pair` role accepts an unknown server, and the six-digit code protects that case.
- **LAN only.** The PC closes, before TLS, any peer whose address is not on a directly connected
  subnet of a local, up, non-loopback interface (IPv4 subnet, IPv6 link-local, or an on-link IPv6 prefix).
  Loopback is allowed only when the environment has `LINKABLE_TEST_LOOPBACK=1`.
  The phone only connects to private, link-local or on-link addresses.
- `TCP_NODELAY` on every socket on both sides. PC sets `TCP_USER_TIMEOUT` to 20 s.
- Deadlines on the PC: 5 s for TLS, then 5 s for `hello`. At most 16 connections that have not yet
  finished `hello` in total and 4 per address. At most 24 authenticated connections per phone.

### 1.1 Frames

After TLS, both directions carry frames:

```
u32 big-endian  length      number of bytes that follow (kind + payload), 1 ..= 1_048_577
u8              kind
[length-1]      payload
```

A length of 0 or above the maximum closes the connection. Kinds:

| kind | name | payload |
|---|---|---|
| `0x01` | JSON | one UTF-8 JSON object with a string field `t` (its type) |
| `0x02` | DATA | file bytes (role `file`) |
| `0x10` | INPUT | bytes typed by a viewer (role `term`) |
| `0x20` | SNAPSHOT | see 4.2 (role `term`) |
| `0x21` | OUTPUT | terminal bytes (role `term`) |
| `0x22` | reserved | only on the host's Unix socket, between the host and the PC viewer |

JSON rules: field names are `snake_case`. **Ignore unknown fields and unknown `t` values.** Missing optional
fields equal `null`. Binary values are standard base64 with padding. Times are Unix milliseconds. An unknown
kind, invalid JSON or a missing required field closes the connection with `error{code:"bad_request"}`.

### 1.2 Hello

The phone's first frame, within 5 s:

`{"t":"hello","v":2,"role":"pair|control|term|file","name":"Pixel 8","app":"2.0.0"}`

The PC answers `{"t":"welcome","v":2,"name":"my-laptop","app":"2.0.0"}` or an error and closes:

`{"t":"error","code":"not_paired","message":"human readable"}`

Codes: `not_paired`, `pairing_closed`, `busy`, `version`, `bad_request`, `not_found`, `not_allowed`, `internal`.
Names are cut to 64 characters and stripped of control characters by the receiver.

A phone has one `control` connection. A new `control` connection from the same phone **replaces** the old
one at once (the PC closes the old one). `term` = one connection per viewed terminal. `file` = one
connection carries transfers one after another; the phone uses at most 3 at a time.
Closing `control` does not close `term` or `file` connections. Unpairing closes everything.

**Authority.** Every connection holds a *grant*: the phone's identity plus a generation number that changes whenever the phone is
unpaired, paired again or has a permission changed. Any effect (running input, publishing a file, showing a notification, unpairing) checks,
under the same lock that changes grants, that its grant is still current and allows it; work that was queued or running under an old
grant is dropped. A replaced `control` connection loses its authority at the moment of replacement, including requests already read
from it. What the user decides on the PC itself does not depend on any connection.
A plain reconnect does not change the grant: what the PC has already acknowledged stays valid, for example a popup that still waits for a slow
notification service. Pairing again, removing the phone or switching the permission off drops it, also if the service shows it only afterwards.

## 2. Pairing (role `pair`)

Pairing is open only after the user opens it on the PC ("Add phone" or `linkable pair`). It closes after
3 minutes, after success, or after 5 failed attempts. One attempt runs at a time; others get `busy`.

`np`, `nc` = 32 random bytes from the phone and the PC. `spki_p`, `spki_c` = raw 32-byte SHA-256 of each
side's SPKI, **each side using the certificate it actually saw in this TLS session** plus its own.

1. phone → `{"t":"pair_commit","commit":b64(SHA256("LK2-commit" || np))}`
2. PC → `{"t":"pair_nonce","nonce":b64(nc)}`
3. phone → `{"t":"pair_reveal","nonce":b64(np)}`. The PC checks it against the commit; a mismatch fails the attempt.
4. Both compute `code = u64_be(SHA256("LK2-sas" || spki_p || spki_c || np || nc)[0..8]) mod 1_000_000`,
   shown as six digits with leading zeros, grouped `123 456`.
5. The user compares the codes and confirms on **both** devices. Each side sends `{"t":"pair_confirm"}`
   when its own user confirms, or `{"t":"pair_cancel"}` if they decline or time out (60 s).
6. When the PC has both confirmations it stores the phone, then sends `{"t":"pair_done"}`. The phone stores
   the PC when it has confirmed and receives `pair_done`.
7. Pairing an already paired phone again closes its old connections and updates its name, but **keeps its permissions**: a switch the user
   turned off stays off. Only a phone that was removed first starts again with everything on.

Every attempt has a random `attempt` id on the PC. It is part of `AppState.pairing`, and `pair_confirm` and `pair_cancel` must name it,
so a click can never confirm a different attempt from the one on the screen.

Neither side may skip its own confirmation: the PC cannot learn from the phone that the codes matched,
because an attacker in the middle could simply claim it.

## 3. Control connection (role `control`)

Messages flow both ways at any time.

### 3.1 Liveness
Either side sends `{"t":"ping","n":1}`; the other answers `{"t":"pong","n":1}` at once.
The phone pings every 15 s while its app is visible and every 60 s otherwise, and reconnects if no pong
arrives within 10 s. The PC treats a control connection as dead after 150 s without any frame.
The PC sends a ping after 90 s without receiving a frame.
`{"t":"bye"}` announces a deliberate disconnect.

### 3.2 First messages from the PC
1. `{"t":"perms","notifications":true,"files":true,"terminals":true}`, sent again on change. The PC enforces these.
2. `{"t":"icons_have","hashes":["<sha256 hex>", …]}`: app icons the PC already stores (up to 500).
3. `{"t":"terms","list":[TermInfo,…]}`: **all** shared terminals, sent again (complete list, at most every
   100 ms) whenever anything in it changes. Empty when `terminals` is off.

`TermInfo`:
```json
{"id":"k3f9x2","title":"Linkable-v2 · claude","cwd":"/home/me/Linkable-v2","program":"claude",
 "kind":"shell|ai|program","created":1767000000000,"cols":160,"rows":45,
 "pc_open":true,"busy":true,"attention":false,"dark":true}
```
`dark` tells whether the PC terminal has a dark background (`null` = unknown), so the phone can match it. `program` is the foreground program. `kind` is `shell` when that is the shell itself, `ai` for known AI
command-line tools, otherwise `program`. `pc_open` says whether a window on the PC shows it.
`busy` = a command is running and printing. `attention` = it is waiting for the user (3.4).

### 3.3 Notifications (phone → PC)
```json
{"t":"notif_post","seq":17,"key":"<android key>","app":"WhatsApp","package":"com.whatsapp",
 "title":"Mom","conversation":null,"text":"Are you home?","time":1767000000000,
 "popup":true,"reply":"<action id or null>","icon":"<sha256 hex>","icon_png":"<b64 or null>"}
```
- `text` holds **only new content**. If several messages arrived together, they are separated by newlines and
  each group message is prefixed with its sender.
- `popup:false` = put it in the recent list quietly (missed while disconnected).
- `icon_png` (PNG, ≤ 96×96, ≤ 64 KiB) is included the first time per connection when `icon` was not in `icons_have`.
- The PC answers `{"t":"notif_ack","seq":17}` once it has handled it. The phone keeps unacknowledged
  notifications and decides again by the freshness rules after a reconnect.
- `{"t":"notif_remove","key":"…"}`: it was dismissed or read on the phone; the PC withdraws its popup. The recent list keeps it.
- PC → `{"t":"notif_reply","req":5,"key":"…","action":"…","text":"On my way"}`;
  phone → `{"t":"notif_reply_result","req":5,"ok":true,"error":null}`.

**Freshness rules (phone side).** When rules disagree: 5, then 4, then 3, then 2, then 1.
1. *Baseline.* On connect, notifications already on the phone are never popups. Those that were never
   delivered to this PC, were posted while it was disconnected and are under 12 h old are sent with
   `popup:false`; the rest only update the "already seen" memory. The first connection after pairing sends none.
2. *Short gap.* If the previous control connection ended under 60 s ago (monotonic clock), it counts as the
   same session: notifications that really arrived during the gap are sent as popups. The same holds for the first
   connection after the app started: what the phone saw arrive itself less than 60 s before it is a popup.
3. *Only new content.* For messaging notifications, each message is identified by (time, sender, text) and only
   unseen ones are sent. For others, by (title, text). Both are remembered per conversation (notification `key`), so equal texts in two chats are both sent. Re-posting the same content sends nothing. An update
   that contains only old content sends nothing.
   *Coming back.* The same content is new again once it had left the phone for long enough: plain text after 2 minutes ("Missed call, Mom" an hour
   later is a second call), a line of a list after 12 h (mail apps list old lines again), a chat message never. Measured with the monotonic clock;
   the wall clock counts only across a restart of the app or phone, and changing it never makes anything new.
4. *Old content in a new post.* If a notification shows its own time (`when`) and that is more than 2 minutes
   older than the moment it is posted, it is not a popup.
5. Never sent: ongoing, foreground-service, group-summary (unless its group has had no children for 2 minutes), progress/media/
   transport/service/system categories, importance below default, empty text, Linkable's own, and blocked apps.
6. Clocks are never compared between the two devices.
7. *Unacknowledged.* A post counts as delivered only when its `notif_ack` arrives. What was sent or queued but not acknowledged is decided again
   after a reconnect: a popup within the short gap (rule 2), otherwise quiet (rule 1). A post that cannot be queued counts as not sent.
8. *Policy at the last moment.* The app filter and the main switch are checked again right before a queued post is written, that is, when it is its turn on
   the connection, not when it was chosen.

9. *Listener gaps.* When Android detaches and re-attaches the notification listener while the connection stays up, new content that appeared in between is
   sent: as a popup if the gap was under 60 s, otherwise quietly.

**Repeated posts (PC side).** When the text and title are the same as in the last post handled for that `key`, the PC acknowledges it and does nothing else. A `notif_remove` for the
`key` ends this memory: the same words after it are a new message. The phone relies on it for a second "ok" or a second missed call.

### 3.4 Terminal alerts (PC → phone)
`{"t":"term_alert","id":"a81","term":"k3f9x2","kind":"needs_input|finished|bell","title":"Claude needs you","body":"Linkable-v2","time":…}`;
the phone answers `{"t":"term_alert_ack","id":"a81"}`. `{"t":"term_alert_clear","term":"k3f9x2"}` withdraws it.

An alert is made when: the program rings the bell or sends a desktop notification sequence (OSC 9, OSC 777
`notify`, OSC 99); an AI tool goes quiet after at least 8 s of activity and stays quiet for 4 s; or a command
that ran at least 15 s returns to the shell. It is **not** made while the user is evidently looking: a phone is
viewing that terminal (it owns the size because it took it, by `take` or by typing, 4.3; a page that is only attached, or got the size because another viewer left, does not count), or something was typed into it on the PC in the last 20 s. One open alert per
terminal; typing in or viewing the terminal clears it. While no phone is connected the newest alert per
terminal waits up to 10 minutes. The PC remembers which alerts each phone still shows, also across connections, so that a clear
that happened while it was away is sent when it returns.

### 3.5 Other
- phone → `{"t":"term_end","term":"k3f9x2"}`: end that terminal (hangup, then kill after 3 s).
- PC → `{"t":"file_offer","id":"…","name":"a.pdf","size":123,"mime":"application/pdf","mtime":…}`; the phone then
  pulls it (5.2). Either side: `{"t":"file_cancel","id":"…"}`. Offers not yet finished are repeated on every new control connection.
- `{"t":"unpair"}`: the receiver forgets the sender. Sent before closing. If the other side cannot be reached, the user is told to remove it there too.

### 3.6 Agent messages

An Android client that supports agent messages sends `{"t":"agent_ready"}` on each control connection. The PC sends agent messages only when exactly one connected phone advertises support and permits Terminals.

- PC → `{"t":"agent_notice","id":"…","term":null,"title":"…","body":"…"}`. The Android app can post a private notification.
- PC → `{"t":"agent_question","id":"…","term":null,"prompt":"…","choices":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}],"allow_text":false}`. Use two to eight choices, with optional written input, or an empty choice list with written input enabled. At most one question is pending per phone connection.
- Phone → `{"t":"agent_answer","id":"…","choice":"yes"}` or `{"t":"agent_answer","id":"…","text":"…"}`. Omit both answer fields to cancel. An answer is accepted only from the intended control connection while the request is pending. Answers go to the local requester as structured data.
- PC → `{"t":"agent_question_clear","id":"…"}` when the request finishes. The phone clears its pending questions when the control connection or permission is lost. Questions expire after the requested deadline and are kept only in memory.

An agent message's `term` optionally names a currently shared terminal. The rule that terminal bytes arrive through the terminal connection still applies.

## 4. Terminals (role `term`, and the host's Unix socket)

The phone's `term` connection and a local viewer on the host's Unix socket speak the same viewer protocol.
The daemon forwards frames between them.

After `welcome`, the phone sends `{"t":"attach","term":"k3f9x2","cols":48,"rows":30}`. On the Unix socket
the first frame is `{"t":"attach","viewer":"pc|phone|observer","cols":160,"rows":45}`. An `observer`
gets only `meta`, `alert` and `exit`. The phone's dimensions are kept in the attach message for compatibility.

### 4.1 Viewer → host
- INPUT: raw bytes to type.
- `{"t":"resize","cols":48,"rows":24}`: a PC window resized. The host ignores this message from phones.
- `{"t":"take"}` / `{"t":"release"}`: on the PC, claim or give up the program's size. On the phone, report whether the page is visible so the host can suppress alerts for it.
- `{"t":"end"}`: end the terminal.
- On the host's Unix socket, an observer can send `{"t":"share","enabled":true}` or `false`. The host replies `{"t":"sharing","enabled":…}` after changing the state. For an End requested by a phone through its control connection, the daemon sends `{"t":"end","shared_only":true}` so the host checks that it is still shared.

### 4.2 Host → viewer
- SNAPSHOT: `u16_be cols, u16_be rows, bytes`. The viewer **resets** its emulator to that size and feeds it the
  bytes; the result is the exact current state including up to 2,000 lines of history (a viewer may keep fewer), colours, cursor and modes.
  Sent on attach and after every size change. Split across several SNAPSHOT frames when larger than one frame:
  bit 15 of `cols` set means "more follows"; only the first one resets.
  All parts together are at most 8 MiB; the host leaves out the oldest history to stay below it.
- OUTPUT: raw program output, in order. Sequences that ask the terminal a question are removed, because the
  host answers them itself. **Viewers never send emulator replies.** Phones additionally never receive clipboard writes (OSC 52) or single
  control sequences above 64 KiB; the PC viewer gets both unchanged, so programs keep working as in an ordinary terminal.
- `{"t":"size","cols":48,"rows":30,"owner":"you|pc|phone|none"}`: always sent just before the SNAPSHOT it belongs to.
- `{"t":"meta",…}`: the TermInfo fields, on change. An optional `pc_input` value changes when the PC types, so the phone can reset keyboard composition independently of the size. Older viewers still receive `pc_typed_ago_ms`.
  A private host includes `private:true` in its local metadata. The daemon does not publish that terminal to phones.
- `{"t":"alert","kind":…,"title":…,"body":…,"time":…}` and `{"t":"alert_clear"}` (observer only), and `{"t":"exit","code":0}`; then the host closes.

### 4.3 Who decides the size
The program has one grid, controlled by the PC window. When several PC windows are attached, typing or `take` makes that window the owner.
`release` or a disconnection hands the size to the most recently active other PC window. With no PC window, the program keeps its last dimensions.
The host clamps PC window sizes to 10–500 columns and 3–300 rows.

The phone keeps its emulator at the announced size so cursor-addressed programs render correctly. Its font, viewport, fit and zoom are local.
After a page has been settled and visible for 400 ms the phone sends `take` to suppress its alerts. It sends `release` when the page leaves view.
Input from either device reaches the same program.

### 4.4 Slow viewers
The host queues at most 1 MiB per phone viewer, plus at most one snapshot; newer size changes replace a snapshot that has not started. When that is exceeded it drops the queue and sends a fresh
`size` + SNAPSHOT once the viewer drains, so a slow phone never slows the program or the PC. The local PC
viewer applies normal back-pressure.

### 4.5 Private terminal profile

`linkable ready` starts a shell in a private Linkable host. The daemon does not list it for phones and the host refuses phone viewers. From inside it, `linkable agent broadcast` enables sharing of the running shell. `linkable agent stop` withdraws it and disconnects phone viewers. The PC viewer and shell keep running through both changes. Phone commands that end a terminal are refused while it is private. The ordinary `linkable` entry point starts shared as before.

## 5. Files (role `file`)

### 5.1 Phone → PC
phone → `{"t":"file_push","id":"<uuid>","name":"IMG_1.jpg","size":12345,"mime":"image/jpeg","mtime":…}` (`size` may be null)
PC → `{"t":"file_go","offset":0}` (offset > 0 resumes) or `error`. `busy` is temporary (an earlier attempt is still closing): retry with back-off.
phone → DATA frames (up to 1 MiB each) from `offset` → `{"t":"file_end","sha256":"<hex of the whole file>"}`
PC → `{"t":"file_done","name":"IMG_1 (2).jpg"}` or `{"t":"file_bad","reason":"hash|size|disk"}`.
The connection is then free for the next `file_push`.

### 5.2 PC → phone
phone → `{"t":"file_pull","id":"…","offset":0}`; PC → `{"t":"file_info","id":"…","name":…,"size":…,"mime":…,"mtime":…,"offset":0}`,
DATA frames, `file_end`; phone → `file_done` or `file_bad`.

### 5.3 Rules for the receiver
- Write to a hidden partial file on the same filesystem; move it into place only after size and hash match.
  Partials are kept 7 days for resuming. On `hash` failure the partial is deleted and the sender retries once from 0.
- The name is untrusted: keep only its last path component, drop control characters, leading dots and `/`,
  limit it to 200 bytes, never overwrite (add ` (2)`), never follow symlinks.
- Destination: `~/Downloads/Linkable` on the PC, `Download/Linkable` on the phone.
- A cancelled transfer deletes its partial. Unpairing cancels all of that phone's transfers, queued ones too.
- Disk: refuse or stop (`file_bad{reason:"disk"}`) when free space would fall below 1 GiB on the PC or 200 MiB on the phone; with an unknown size, check
  while writing. Keep at most 20 partials per device; the oldest idle one goes first.

## 6. Discovery

mDNS service `_linkable2._tcp.local.`, instance name = PC name, TXT: `v=2`, `id=<first 16 hex of device_id>`,
`name=<PC name>`, `pair=1` only while pairing is open. TXT data is a hint and never grants trust. It is visible to
everybody on the network, like the host name that Linux already announces.
The phone tries the last known address first and browses at the same time; whichever connects first wins.

## 7. Local control socket (PC only)

`$XDG_RUNTIME_DIR/linkable/daemon.sock` (directory 0700, socket 0600, peer uid checked). Same framing, JSON only.
Request `{"t":"req","id":1,"cmd":"state","args":{}}`; answer `{"t":"res","id":1,"ok":true,"data":{…}}` or `{"t":"res","id":1,"ok":false,"error":"…"}`.
After `subscribe`, the daemon sends `{"t":"event","name":"state","data":AppState}` on every change (at most every 100 ms).
The answer to `subscribe` is the current `AppState`.

Commands: `state`, `subscribe`, `pair_open`, `pair_close`, `pair_confirm{attempt}`, `pair_cancel{attempt}`,
`unpair{phone}`, `set_perm{phone,perm,on}`, `send_files{phone|null,paths}`, `cancel_transfer{id}`,
`clear_transfers`, `term_added{id}`, `term_end{id}`, `notif_reply{key,text}`, `clear_recent`.

Agent commands: `agent_status` returns the number of eligible phones; `agent_notify{term,title,body}` sends a notice;
`agent_ask{term,prompt,choices,allow_text,timeout_seconds}` returns a request ID or `{"status":"unavailable"}`.
`agent_poll{id}` returns `waiting`, `answered` (with `choice` or `text`), `cancelled`, `timed_out`, or `unavailable` in its `status` field.
`agent_cancel{id}` clears a pending request.

```json
AppState = {
 "name":"my-laptop","version":"2.0.0","port":47820,"addresses":["192.168.1.5"],
 "phones":[{"id":"<device_id>","name":"Pixel 8","online":true,"unsaved":false,"last_seen":…,"address":"192.168.1.20",
            "perms":{"notifications":true,"files":true,"terminals":true}}],
 "pairing":{"open":true,"until":…,"stage":"waiting|compare|confirmed|done|failed","attempt":"…","code":"123456","phone_name":"Pixel 8","error":null},
 "terms":[TermInfo],
 "transfers":[{"id":"…","phone":"<device_id>","dir":"to_phone|to_pc","name":"a.pdf","size":1,"done":0,
               "state":"waiting|active|done|failed|cancelled","error":null,"path":"/…|null","opens":false,"time":…}],
 "recent":[{"key":"…","chat":"…","app":"WhatsApp","title":"Mom","text":"…","time":…,"missed":false,"can_reply":true,"icon_path":"/…|null","phone":"<device_id>"}]
}
```
`phones[].unsaved` is true while a removal could not be saved. `transfers[].opens` is true for a completed
received file that the daemon checked for safe opening. Both fields default to false when omitted.

`recent[].key` names one item and is never used again, not even after a restart of the daemon. `chat` is opaque and equal for items of the same phone and
notification `key`; it is also different after a restart. `recent` and `transfers` are ordered newest first.
`recent` holds the last 100 items in memory only; notification text is never written to disk or logs.

Host sockets live in `$XDG_RUNTIME_DIR/linkable/terms/<id>.sock`. The daemon scans that directory when it
starts, and a new host announces itself with `term_added`. Terminals therefore survive a daemon restart.
