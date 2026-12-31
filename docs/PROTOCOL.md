# BYOND 516.1694 Wire Protocol — RE Findings

Status: Phase 3 in progress. Ground-truth binaries and a test world are set up.

**Project directive (user, 2026-12-24):** byte-for-byte parity with BYOND's
internal implementations is NOT required. Our own Rust implementations need
only 100% SS13/Goonstation game accuracy. Wire formats we must PARSE (frames,
datum streams, rsc) are decoded from live DD captures; formats we only need to
PRODUCE (login blobs, rsc containers) may replay captured constants. Pure
"replicate BYOND internals" targets (blobA/blobB synthesis, 0x6b2d container
checksums) are deprioritized.

## Local assets

| What | Where |
|------|-------|
| Linux DreamDaemon + SDK (runs natively) | `~/ss13re/byond-linux/byond/bin/DreamDaemon` (needs `LD_LIBRARY_PATH` to bin/) |
| Windows client (runs under Wine after `vc_redist.x86.exe`) | `~/ss13re/byond-win/byond/bin/byond.exe` |
| Shared core (client+server logic) | `libbyond.so` (32-bit ELF, ~480 exported Dung symbols) / `byondcore.dll` (PE32, 2836 named exports) |
| Test world (compiled, runs) | `~/ss13re/testworld/` — `LD_LIBRARY_PATH=.../bin DreamDaemon test.dmb 51945` |
| Chat test world (say/EMOTE verbs) | `~/ss13re/re/chatworld/` — same run line with `diff.dmb`; source has `mob/verb/say` + `EMOTE` logging to `world.log` (stdout under `-ultrasafe`) |
| Ghidra projects | `~/ss13re/re/` (`libbyond`, `proj4`=byondcore), scripts in `~/ss13re/re/scripts/` |
| Old OpenDream BYOND-style protocol (pre-Robust) | `~/ss13re/protocol-ref/` (git: OpenDream commit 56c69578) |

## What we know

### Game-port wire framing — CONFIRMED (instruction-level, libbyond.so)

Message = **`[u16be type][u16be len][len bytes payload]`** (4-byte header).
*(Post-handshake, once the cipher key is established, the payload is ciphered
and a 2-byte seq prefix is added — see "Post-handshake frame format". The
pre-handshake observations below used raw probes before the key exchange was
decoded.)*

Evidence (reader state machine, reader fn spans ~0x48c400–0x48d500; conn object in ebx):
- State 1 (0x48c930): `ReadSocket(fd, conn+0x110, 4)` into a 4-byte header
  buffer at conn+0x110.
- Header parse (0x48ca1a): calls helper **0x4b2230** twice with a cursor struct
  — the helper reads 2 bytes big-endian *and advances the cursor*, so first call
  yields type → conn+0xfc (u16), second yields len → conn+0x100 (u32 storage).
  Helpers: 0x4b2230 = read_u16be(cursor,buf), 0x4b22b0 = read_u32be, 0x4b2260 = read_u32le.
- `cmp word [conn+0xfc], 0x3ff; ja close` — **type must be ≤ 1023** (0x3ff).
- len 0 → message delivered immediately (0x48cd07); else state 2 copies payload
  into conn+0x108 buffer until conn+0x100 bytes arrive (0x48c7b8), then
  completion path 0x48ccf6.
- Completion dispatch (0x48cbaf):
  - type 0xe4 → close connection (unless mid-something; also special-cased earlier).
  - type 0xa0 → 0x48d0a0: payload = `[u16be subtag][u32be value]` where value
    must be ≤ 0xffffff (subtag overwrites conn+0xfc); sets conn+0x81 flag.
  - type 0xa1 → validated by FUN_004830a0 (fail → close); payload buffer gets
    +1 realloc'd and NUL-terminated; conn+0x81 = 1.
  - **all other types** → delivered to the connection object's vtable slot
    **+0x10**: `call [*[conn]+0x10]` with (conn, &conn+0xfc, 1). If conn+0x10
    (an upstream forwarder fn) is set, message is first pushed via FUN_00482b40.
- Other reader states (same fn, other connection modes): state 3 = CRLF-terminated
  line reader (max 0x1f3=499 bytes, CRLF → 0x48d1b2); state 4 = '>'-terminated
  reader (max 0x3e7=999, '>' → 0x48d061 with retry counter at conn+0xf5, closes
  after 0x64 retries — vtable check 0x285780).
- **Rolling 16-bit keepalive counter**: conn+0x16 is a sub-state flag; when flag
  == 1 the reader consumes a 2-byte value, compares to conn+0x14, and rotates:
  `next = (cur * 0x43d4) mod 0xFFF1` (65521 = largest prime < 2^16), 0 → 1;
  if gate value conn+0x18 ≤ 0x19c the counter just increments linearly. Mismatch
  → 0x48d33e (close path). This is likely the anti-desync tick echoed inside
  framed messages.
- Server-side conn object layout: +0x8 fd, +0x14 expected counter, +0x16 flags,
  +0x18 counter gate, +0x81 processing flag, +0xa0..0xc8 rx byte counters,
  +0xf3 state byte, +0xf5 retry count, +0xfc type, +0x100 len, +0x108 payload
  ptr, +0x110 4-byte header buf, +0x53c/0x540/0x544 socket read-buffer trio.

### Handshake & key agreement — FULLY DECODED & LIVE-VERIFIED (2026-07-19)

Client → server, immediately after TCP connect: frame **type 1**, 190-byte
payload, all fields LE:

```text
u32 version     = 516
u32 subversion  = 276
u32 T           — client random 32-bit nonce (the client's key share seed)
u16 0
u32 1694        — build number
168 zero bytes
f32 1.0
```

Server handler: type-1 dispatch at **0x3f4c49** → handler **0x3eeeb0**. It
reads the three leading u32s: #1→conn+0x560/+0xbc, #2→local, #3→**conn+0x10
(the cipher key field!)**, then at 0x3eef42: `conn+0x10 += ((#2<<16) + #1)`.
So the initial key is

```text
key0 = T + (subversion << 16) + version      (u32 wrap; both sides compute it)
```

With T=0x11223344, sub=276, ver=516 → key0 = 0x12363548 (verified at the
ENCRYPT breakpoint).

Gates: version must be >489 and ≤ cap@[0x7f4b10]; subversion ≤ 0x204.
`version > 0x1ff` triggers path 0x3ef110: lookup object for WORD[conn+0x55c],
stores version at [obj+0x10], sets WORD[obj+0x34]=1 (0x3eef9c).

**Empirical version gate — the version wall (CAPTURED 2026-12-31, DD 516.1694):**
a hello whose `version` is below the world's minimum is refused with a **type-0,
len-7 frame**, ciphered under the key0 of the *declared* version, plaintext

```
+0   u16le reason          ; 5 observed (fugue lists 4/5 together; 4 NOT observed)
+2   u32le requiredVersion ; the world's minimum BYOND version
```

then DD closes TCP. Sweeping the hello's `version` one value at a time (everything
else the normal native flow; tool `byond-protocol --example verwall PORT [VER SUB
BUILD]`, examples/verwall.rs; live regression `tests/live_versionwall.rs`):

| world | requiredVersion | plaintext | ≤ rejected | ≥ joins |
|---|---|---|---|---|
| testworld (test.dmb) | 490 (0x1ea) | `05 00 ea 01 00 00` | 488, 489 | 490… |
| re/walkworld (diff.dmb) | 514 (0x202) | `05 00 02 02 00 00` | 489…513 | 514… |

So **requiredVersion is the world's minimum BYOND version, not a constant of the DD
binary** — two worlds, two values; in each the lowest version that joins equals the
requiredVersion (the payload's own number proves the parse). testworld enforces the
generic >489 floor from the gate note above (490); walkworld's diff.dmb carries a
higher world minimum (514), so it also refuses 490–513 that testworld accepts.
testworld's bytes are exactly the example in fugue's dec_s2c_0000_session_end.cpp
(`05 00 | ea 01 00 00`), so that example is a real capture, not synthetic.

The raw wire differs run to run and version to version (`3f ae b0 f3 c3 c3 09`,
`ea b4 b6 f4 43 43 09`, `45 57 59 5d 5e 5e 09`, `4c ff 01 87 68 68 09`) yet every one
decrypts, checksum-verified, under its own declared version's key0 to that world's
plaintext — so it is genuinely key0-ciphered, not plaintext. This is the handshake-time
form of session-end reason 5 (see "Session end: s2c 0x00"); reason 4 is unobserved
(a synthetic parser case only), and 6, 9, 0x0b, ≥ 0x0c remain unobserved. The client's
parse/name is version-agnostic (it reads requiredVersion from the payload), so it is
correct for any world.

**Response (encrypted with key0 — see "Wire cipher" below):**

Payload built at 0x3ef00a..0x3ef0b0 on the msg object:
- 0x481d20 u32 `0x204` (516), 0x481d20 u32 `0x1ea` (490), 3 small bytes,
- **N "spin" u32s** from clock helper 0x4c2ff0 — loop A emits while
  `(v + 0x71bd632f) & 0x4008000 != 0`,
- **X** — a per-connection random u32 key contribution, pushed by the
  vtable `+0x58` method (`[vtable+0x58](conn,msg)` @0x3ef0a2; the value sits
  at [esp+0x1c], read by the appender trace @0x3ef0a5),
- **M spin u32s** — loop B while `(v + 0x17db36e3) & 0x402000 != 0`.

So the response tail layout is `[loopA: N u32s][X u32][loop2: M u32s]`,
explaining the historically "non-deterministic" response lengths (N,M vary
with the clock; observed plaintext 59 wire bytes total). The whole response
is then **encrypted with key0** and sent as a type-1 frame — proven by the
ENCRYPT breakpoint firing with `key=12363548` and by the client code below.

**Client side** (response handler 0x2837b0, dispatcher 0x283a40):
decrypts with key0 (client knows T), parses `[u32 ver][u32 490][3 bytes]`,
reads u32s until `(v + 0x71bd632f) & 0x4008000 == 0` (0x2838d0–0x2838f8),
reads the next u32 as X and does `conn+0x10 += X` (0x283900–0x283909), then
reads until `(2v + 0x2fb66dc6) & 0x804000 == 0` (loop B, condition doubled),
then version checks and builds the Login command (0x283400).

**Final session key = key0 + X** on both sides (server adds X @0x3ef0ac,
client at 0x283900). X varies per connection (observed 0x419f8644,
0x5612d894) and appears as a plain LE u32 in the decrypted response tail.
VERIFIED live: DreamDaemon RX-verified our frames encrypted under KF and
TX-encrypted its replies with KF.

### Post-handshake frame format — VERIFIED LIVE (2026-07-19)

After the key exchange both directions use:

```text
TX: [u16 seq][u16be type][u16be len][len bytes encrypted payload incl. checksum]
RX: [u16be type][u16be len][len bytes encrypted payload incl. checksum]  (NO seq)
```

- The 2+2 header is **plaintext**; only the payload is ciphered.
- The seq field is **TX-only**: live capture of the server's encrypted
  type-0 reply showed `00 00 00 03 ..` = [type][len][wire], no seq prefix.
- **`len` includes the trailing checksum byte** → plaintext len = len − 1.
  (Encrypting the header, or excluding the checksum from len, both cause
  VERIFY-FAIL + stream desync — tested.)
- **Seq**: server reads 2 raw bytes, compares against WORD@conn+0x14 —
  **seeded from the hello pad field** (payload offset 12; live-verified:
  pad=0x1234 + login seq=0 → "BUG: Sequence number 1234 expected but 0
  received"). Accept → rotate `next = (cur * 0x43d4) mod 65521`, 0 → 1
  (assembly 0x48cfd5: imul 0x43d4, magic-divide by 0xfff1, cmove 1); the
  linear `+1` branch (conn+0x18 ≤ 0x19c) is not hit on 516 worlds.
  0x43d4 generates the full multiplicative group mod 65521 → the chain is a
  single 65520-cycle over all nonzero u16. Mismatched frames are dropped and
  the NEXT frame closes the connection ("BUG: Sequence number %4X expected
  but %4X received" @0x48d33e). VERIFIED over 31 consecutive transitions
  (walked by seeding fresh connections' pad with the expected value) plus a
  real-Windows-client capture chain (0x5035→0x89b3→0x049e→0x3f2f→0x9b0e→…).
  A wrong-seq probe corrupts the connection, so one transition per probe.
- Server RX path: dispatch 0x48cb9c → verify 0x48d015 calls **cdecl**
  0x482b40 with args at [esp+4]/[esp+8] (arg1 = &struct{conn+0xfc: +4=len,
  +0xc=dataptr}, arg2 = key). Fail → 0x48d385.
- On verify failure the server sends a 3-byte type-0 frame (plaintext
  `00 00`, or `0b 00` on reject) encrypted with KF, then closes — this
  explains the old mystery `0000 0003 xx 0b` captures.
- A verified type-0 frame was accepted and answered with type-0 len-3
  (plaintext `00 00`) under KF. A second frame with seq=1 passed the seq
  gate but drew no reply — the server appears to wait for Login.
- Client msg dispatcher 0x283a40: type 1→0x2837b0 (handshake response),
  0x28/0x1f→0x48ad90, 0x1c→0x282740, 0x36→special, 0x9e/0x9f→0x489e80,
  else→0x20f930 ParseCommand.

### Wire cipher — FULLY DECODED & VERIFIED (0x482bb0 encrypt / 0x482b40 decrypt+verify)

In-place stream cipher on the message payload, applied at send-site 0x48c048–0x48c078 **only when `conn+0x10 != 0`**:

```
encrypt(K, in):  c = 0; out[i] = ((K >> c) + ((c + in[i]) & 0xff)) & 0xff;  c = (c + in[i]) & 0xff
                 then append checksum byte c to out; length += 1
decrypt(K, wire): ck = wire[-1]; for i: plain[i] = (wire[i] - c - (K >> c)) & 0xff; c += plain[i]
                  valid iff final c == ck
```

- **Key K = conn+0x10** (u32 LE). Initialized by the type-1 handshake to
  `key0 = T + (sub<<16) + ver` (0x3eef42), then `+= X` from the encrypted
  handshake response (server 0x3ef0ac / client 0x283900). Final key is
  **secret** (derived from server-random X) — earlier "not a secret" note was
  from pre-key-agreement probes where both u32s were probe-controlled.
- Cipher primitive verified live two ways: probe #1=1000,#2=517 → key
  0x020503e8 → payload `04 00 05 02 00 00` → `ec 42 47 8c ab ab 0b`
  (checksum = Σ bytes); and the full 516 handshake with live RX/TX verify.
- Cipher applies to the **payload only** (frame header is plaintext).
- **Server→client handshake responses ARE ciphered** (with key0) — the old
  "not ciphered / even lengths" conclusion was wrong; those byte strings were
  ciphertext. ENCRYPT breakpoint 0x482bb0 fires with key=key0 on the
  response path.
- Pre-step 0x482c30 = builder→builder clone (copies type u16 @+0, flag byte @+2, meta @+0x422, dword @+0x41c, then secure reserve + copy); called at the cipher site when msg struct byte +3 ≠ 0.
- 0x482b40 (decrypt+verify) is the RX verifier — called from the reader at 0x48d020 on the received message struct (conn+0xfc) and from many send sites with per-object key `[obj+0x6a8]`.

### Message builder primitives (all decoded)

- `0x480ed0(buf, type)`: init — +0=u16 type, +2=0 flag, +4..0xb header block (size=0, cap=4), +0xc data ptr → inline buf+0x18 (inline capacity ≈0x403 bytes), +0x41b/+0x41c counters, +0x420=4.
- `0x481710(buf, needed)`: reserve/grow. `0x481310(buf)`: flush pending chain (4801b0 per entry) + reset write cursor (+4=0).
- `0x481d20(buf, u32)` / `0x481cd0(buf, u16)` / `0x481bf0(buf, byte)`: append LE u32/u16/raw byte (verified dynamically: 490 → `ea 01 00 00`).
- Reader helpers: 0x4b2230 read_u16be(cursor), 0x4b22b0 read_u32be, 0x4b2260 read_u32le.

### Exported symbol map (libbyond.so)

`nm -D` gives ~2241 real symbols (dump: `/tmp/symbols.sorted`): full `DungClient::*` (~150: GenClickCommand family, ParseCommand, Login/Logout/RovingLogin, GuestLogin...), `DungServer::*`, `DungPager::*`, `SocketLib::*` (WriteSocket @ 0x48dd60 = gdb anchor), `PwordCrypt` @ 0x46d440, `vtable for DungServer` @ 0x692e7c, `vtable for DungClient` @ 0x67f8fc. Internal net handlers (0x3ee000–0x40bxxx) are stripped but bracketed by these.

### Game-port observed server behavior (test world :51945, BYOND 516.1694)
- No unsolicited banner on connect; responses purely reactive.
- type 0x0000 (any payload ≤ 65535) → `00 00 00 02 00 00` = [type 0][len 2]
  [payload `00 00`] — generic ack; the 2-byte payload matches the keepalive
  counter echo shape (initial counter 0).
- type 0x0001 → deterministic content-derived response: len 0–3 →
  `00 00 00 06 05 00 ea 01 00 00` ([type 0][len 6][05 00 ea 01 00 00]);
  len 4–7 → **no response**; len ≥ 8 → 7-byte response. Non-linear in payload
  (bytes 2,3 no influence; byte 1 → doubling deltas). Server logs
  `BUG: Network message underflow (1,0)` / `(1,1)` — reporter FUN_00482180
  prints (u16 type, u32 at msg+4), i.e. (type, len).
- type 0x00bf → fixed `00 bf 00 01 01` regardless of payload.
- type 0x00a0 → silent; 8-byte payload → RST (matches `value ≤ 0xffffff` gate
  failing on u32be read).
- types 0x00a1, 0x00e4 → immediate RST (state-gated: login not established).
- type ≥ 0x100 with framing bytes `01 00 00 00` → `BUG: Network message
  underflow (256,0)` then RST — consistent with type>0x3ff close + logging.
- Silent types: 2..0x13, 0x2b, 0x42, 0x43, 0x4b, 0x52, 0x53, 0x58, 0x5f, 0x7b,
  0x88, 0x94, 0x95, 0xa2, 0xc0, 0xec, 0xd9, 0xdb.

### Server death mid-session (live-proven 2026-12-31, `tests/live_disconnect.rs`)
With a healthy session (login + rsc + ready done), `kill -9` on DreamDaemon:
- the client's `read()` returns EOF/reset promptly (detected < 10 s, usually instantly); `ByondSession::pump` maps that to
  the sticky `closed` flag. A write after the RST lands fails with `Broken pipe (os error 32)` — the first write can
  succeed locally, so treat send-failure as retryable-once, not fatal-by-itself.
- No BYOND-level goodbye frame exists: the server just stops. Nothing to decode; this is pure TCP behaviour.
- `drain_frames` in the driver now returns early when `closed && rx.is_empty()` (measured 14 µs on a dead session).
Not proven: graceful FIN path (DD exiting by itself) — same `read() == Ok(0)` code path expected, untested.
Correction 2027-01-01: `world.Reboot()` does NOT take this path — it sends s2c 0x1e (empty payload) and leaves the
session OPEN (no FIN); see "World restart: s2c 0x1e" below.

### Hub protocol (dtclink.cpp) — NOT the game port
- Hub/relay messages use a different framing: struct `{u16 type, u16 ?, u32 len}`.
- Dispatcher switch (region 0x47eba0, string "hub msg type=%hu, length=%u")
  handles types 0x00,0x2b,0x42,0x43,0x4b,0x52,0x53,0x58,0x5f,0x7b,0x88,0x94,
  0x95,0xa2,0xbf,0xc0,0xec,0xd9,0xdb. Server client list: server obj +0x74c →
  linked list of 0x45c-byte client objects.

### Architecture
- One shared "Dung" library implements both sides: `DungClient` (client) and
  `DungServer` (DreamDaemon). Source paths in crash traces:
  `C:\BYOND\Code\dung\libdung\client\dungclient.cpp`, `...\net\Wsocklib.cpp`.
- Transport: plain TCP. **The server RSTs any malformed first packet** — there
  is a strict binary handshake before the command phase ("Connection failed
  during/before/after handshake. (code %d)").

### Command layer (post-handshake)
- Commands are NUL-terminated text, parsed by `DungClient::ParseCommand(buf, u8, u8, u8)`
  → internal `FUN_1001a540`-style dispatcher with a connection state byte
  (observed states: 0,1,2,3,5,10,13; state 2 handles "Incorrect password for key").
- Confirmed command names: `Login`, `sendmaps`/`SendMaps`, plus generated
  input commands: `GenKeyLoginCommand`, `GenConnectToServerCommand`,
  `GenClickCommand`, `GenDblClickCommand`, `GenMouseDownCommand`,
  `GenMouseDragCommand`, `GenMouseDragMoveCommand`, `GenMouseDropCommand`,
  `GenMouseMoveCommand`, `GenMouseOverCommand`, `GenMouseUpCommand`,
  `GenMouseWheelCommand`, `GenRovingKeyLoginCommand`.
- `DungClient::GetCommandPrefix()` / `SetCommandPrefix(char*)` — commands have
  a configurable prefix (transport framing hint).
- `DungThreadTaskHandleNetMsg` / `DungThreadTaskWriteNetMsg` — net msg handling
  runs on worker threads; `DungServer::SetSendMapsThreadCount(int)`.

### Login / auth
- `DungClient::GenKeyLoginCommand(key, password, PwordCryptLevel)`.
- **`Guest` is a magic key**: `GuestLogin()` exists; `GenKeyLoginCommand`
  compares key against "Guest" and flags guest mode (`this[0x14]`).
  `DungServer::AllowGuestLogin_SIO()` gates it server-side.
- `LoginKeyContents` struct, `RovingLogin`, `WebIdLogin`, `ClientGetPassport`
  (hub passport exchange: `ClientHubInfoExchange`).
- Password crypt levels: `PwordCryptLevel` enum (level 2 takes a second string
  param in the send path).

### Login message (type 0x1a / 26) — FULLY DECODED & LIVE-VERIFIED (2026-07-19)

Server parser: libbyond.so `0x35fc10` (dispatched from `0x3f4b68` default case via
`3609c0`). Payload layout (plaintext, inside the post-handshake encrypted frame):

```
ckey        NUL-terminated ASCII key (first byte '?' or '#' -> member-key path)
zero        1 byte, must be 0x00
region      L bytes, obfuscated (see below); L = total_size - pos - hdrlen
tail        hdrlen bytes = [vh][u32 -> client[0x30]][byte -> client[0x20]]
```

- **vh byte** is read from `data[size-6]` (i.e. the FIRST tail byte, before
  decoding). `hdrlen = (vh==0 ? 6 : vh>5 ? vh+6 : 12)`. vh=0 -> hdrlen=6.
- **region** starts at the byte right after the zero byte; its first *encoded*
  byte must also be 0x00 (server reads region[0] region raw only via vh path,
  but C[0]==0 keeps vh consistent).
- Obfuscation codec `0x46b500` (applied twice: static key, then a dynamic key
  whose length byte lives at `0x7f8fa0` / pointer at `0x7f8fa4`; **keylen==0 ->
  no-op**, which is the case for worlds without a key). Static key = 8 bytes
  `<|3^\nq\r[` = `3c 7c 33 5e 0a 71 0d 5b` (file offset 0x686012).
  Decode (reverse order, key index increments 0,1,2,... mod klen from the END):
  ```
  run = 0 (32-bit); idx = 0
  for i in range(len-1, -1, -1):
      eax = (buf[i] - run) mod 2^32        # movzx byte minus full 32-bit run
      d   = (eax - key[idx]) & 0xff
      buf[i] = d
      run  += ((eax & 0xffffff00) | d)    # as signed 32-bit! high bits leak
      idx   = (idx + 1) % klen
  ```
  Encode is the exact inverse (`c[i] = (p[i]+key[idx]+run) & 0xff`, with
  `run += signext(((c[i]-run) & 0xffffff00) | p[i])`).
  NOTE the 32-bit sign-extension quirk: when `buf[i] < run`, the high bits of
  `(buf[i]-run)` are 0xffffff00 and poison `run` — a naive 8-bit model fails.
- Decoded region `D` constraints (all checked):
  - `D[0] == L - 7`
  - `D[1..]` = NUL-terminated string = the ckey again (server compares it to
    "Guest"; else validates via `0x346750`, nonzero -> reject)
  - `D[L-6..L-3]` = two LE words (client[0x48] etc.) — zero takes the clean path
  - `D[L-2] == xorfold(D[0..L-2))` — `0x46b890`: XOR of all bytes (SSE 16-byte
    chunk XOR + psrldq 8/4/2/1 fold)
  - `D[L-1] == bytesum(D[0..L-1)) & 0xff` — `0x46ba20`: paddb+psadbw == sum mod 256
- Free bytes inside D (between the string and the word area) are used to solve
  `C[0]==0` by brute force (C[0] parity is constrained; some L values have no
  solution with 2 free bytes, 3 usually does).
- Rejections: bad zero byte / bad checksums -> 6-byte reason blob + close
  (reply type 0 payload `06 00`); structurally OK -> **LOGIN ACCEPTED**.

Verified live 2026-07-19 against DreamDaemon 516.1694 :52021. Working payload
builder: `/tmp/login26.py` + codec `/tmp/obf.py` (codec verified instruction-exact
against live gdb single-step trace). On success the server sends type 0x3b (59)
topic-tree ("Commands" etc.), then resource/map streaming.

### Post-login connection flow — FULLY DECODED & LIVE-VERIFIED (2026-12-24)

Cross-checked three ways: Python replica, real Windows BYOND 514.1589 client
behind a decrypting MITM proxy, and Rust live test
(`client/crates/byond-protocol/tests/live_postlogin.rs`).

```text
C 0x1a  login (ckey format, see login section)   -> S burst1
C 0x3c  rsc fetch — payload semantics below      -> S 0x9f announcement(s)
C 0x9f  rsc ack  cc331701 ffffffff 00010000 00   -> S 0x9f data (real client)
C 0xb7  READY — empty payload                    -> S burst2 (world init)
C 0x0b  u32le 1                                  -> S 0x6e `01000000`
                                                  (or 0x09 when mob ref known)
C 0x0d  7f 00                                    -> silent
C 0x19  empty                                    -> S 0x18 empty
```

- **burst1**: S 0x3b topic tree (`...Commands\0...`), S 0xef (`ffffffff000000`),
  S 0x0e pre-code world (`cc331701` + res/session id), [S 0x6a `0400000000000000`
  on code worlds], S 0xcd empty.
- **0x3c = resource-cache query.** Payload is a list of u32 rsc content keys,
  but the LENGTH selects the mode (live-tested on DD 516.1694 — see
  "RSC download pipeline" below): 0 bytes → stub announce (key ffffffff,
  name `resources`, size 0x114) whose ack returns an EMPTY data frame;
  1–4 bytes (one u32 key) → single-resource path → per-file 0x9f announce
  (requires the native 47B login — see "Native 22-byte hello" below; with the
  legacy plaintext login this same request gets a type-0 `0200` reject);
  ≥5 bytes (e.g.
  `00000000 00`) → **bundle mode**: one announce (key `f2197419` = bundle id,
  filename `resources`, action `##action=load_rsc`, size = whole .rsc) whose
  ack returns the ENTIRE .rsc gzip-compressed.
- **0xb7 empty = ready trigger** → burst2.
- **burst2** (10x10 test world, mob in view): 0x37 (`64000000` ×2 = 100 fps),
  0xc8 (`2000 2000 0000` = 32x32 icon), 0x3e (6x u16le map/view params,
  scales with map), 0x8d empty, 0xaf `00000000`, 0x72 world info, 0x71
  `01000000`, 0x27 output messages, then datum frames (see below), 0x38,
  0x61, 0x20, 0x08 (atom delta list), 0x07 (in-view atom list), 0x6a.
- **0x26 datum frame** = `[u32le ref][type-name NUL][instance var stream]` —
  per-INSTANCE data (name, icon_state, density, plane...), not a type template.
  See "0x26 datum streams" section below.
- **0x72 world info**: `world-name\0 game-dir\0 8×00 u32le time u32le 0
  map-name\0 u32le 0x204 u32le 2 u32le 2 rsc-md5\0 u32le 514`.
- **MAP STREAMING REQUIRES A NON-EMPTY VIEW**: the client mob spawns at
  (0,0,0); dmm coords must be ≥ 1, so a z=1 map leaves the mob in nullspace
  and burst2 contains NO 0x26 turf frames (even for the real client!). Fix:
  relocate the mob in `mob/Login()` (`src.loc = locate(x,y,z)`), or place a
  `/mob` marker in the dmm (that marker mob is an NPC, NOT the client's mob).
  With the mob on a turf, burst2 grows turf/area datum + 0x08/0x07 frames.

#### RSC resource download pipeline — FULLY DECODED (2026-12-24)

Verified against a real 516 Windows client (`dreamseeker.exe "byond://..."`
under wine, `WINEPREFIX=~/.wine`) through the decrypting MITM proxy; capture
`/tmp/rsc_mitm1.pkl`. `byond.exe` does NOT auto-connect to byond:// URLs —
use dreamseeker.exe. A cache HIT skips 0x3c/0x9f entirely (client goes
straight to 0xb7).

Handshake (cache-miss client):
```text
S 0x0e  [u32 rscKey][u8 03]              (pre-code world burst; rscKey = see below)
C 0x3c  [u32 00000000]                   cache query
S 0x9f  [u32 rscKey][ffffffff][00000000][02000000][u8 01]
        [u32 fileSize][u8 83][filename NUL]['##action=load_rsc' NUL][00]   (51 B)
C 0x9f  [u32 rscKey][ffffffff][00010000][00]                               (13 B ack)
S 0x9f  [u32 rscKey][ffffffff][01000000][02000000][00000000]
        [payload = obfuscated file bytes, len == file len]                 (data)
C 0xb7  empty                     -> S burst2
```
rscKey is the **.rsc content key**: the LE u32 at file offset 6 of the
compiler-generated `.rsc` (dm.exe auto-generates `<proj>.rsc` whenever
resources are referenced). dmr test world: bytes `4103c868`; test/six worlds:
`cc331701`.

**.rsc container format** (what DD freads and re-sends per resource):
```text
[u32 filesize-5][u8 01][u8 03][u32 contentKey]   (offsets 0..9; key at 6)
[u32 A][u32 B]                                  (0x6b2d????-prefixed, content-
                                               derived; checksum fn unidentified)
[u32 dataLen][name NUL][data]                  (repeat per resource)
```
Example dmr.rsc (329 B): `44010000 0103 4103c868 | 37222d6b 34222d6b |
29010000 "fresh.dmi\0" <297B PNG-dmi>`.

**Payload obfuscation — SOLVED** (libbyond.so functions 0x4e36a0 / 0x4e3720,
i386; the loader that freads the .rsc is at 0x4820e0, reached from the C 0x9f
ack handler via dispatch 0x3f4c24 → 0x48aebb → 0x48a935 → 0x48212a fread →
0x4e36a0 transform):
```python
def mix(v):                       # all arithmetic mod 2**32
    t = v + (v << 12) + 0x7ed55d16
    t = ((t >> 19) ^ t) ^ 0xc761c23c
    e = (t << 5) + t             # t * 33
    w = e + 0x165667b1
    e = e - 0x160733e3
    e ^= (w << 9)
    u = e * 9 - 0x28fb93b
    return ((u >> 16) ^ u) ^ 0xb55a4f09

def obfuscate(data, seed):       # seed = u32le(contentKey)
    s = seed
    out = bytearray()
    for b in data:
        c = b ^ (s & 0xff)
        out.append(c)
        s = mix((c + s) & 0xffffffff)
    return bytes(out)
```
i.e. XOR with the state's low byte, then the state is re-mixed from
`ciphertext_byte + old_state` (cipher-feedback → deterministic per content,
data-dependent, same length as input). **Decoding** runs the identical state
chain over the wire bytes but emits `wire ^ (s & 0xff)` as plaintext (the
state update consumes the wire byte either way). Verified byte-exact on two
live worlds with different content keys (dmr seed 0x68c80341 = LE of
`4103c868`; dmr2 seed 0xec66a2f8 = LE of `f8a266ec`) and against the client's
own cache file. Implemented in the Rust crate as `byond_protocol::rsc`
(`rsc_obfuscate` / `rsc_deobfuscate`, capture-verified unit tests).

**Bundle mode (0x3c payload ≥ 5 bytes) — live-verified 2026-12-24.** Our Rust
session sends payload `00 00 00 00 00` (5 bytes):
```text
S 0x9f  [u32 f2197419][ffffffff][00000000][02000000][u8 01][u32 0149=329]
        [u8 83]['resources\0']['##action=load_rsc\0'][00]                (announce)
C 0x9f  [u32 f2197419][ffffffff][00010000][00]                           (ack)
S 0x9f  [u32 f2197419][ffffffff][01000000][02000000][00000000]
        [payload = gzip(whole .rsc container), starts 1f 8b]              (data)
```
**Correction to the earlier note** ("gunzips to the exact .rsc"): the gunzipped
bytes are a *modified* container, same length but NOT identical to the on-disk
.rsc — the version/flags byte is `0x83` (vs `0x03`), the contentKey field is a
DIFFERENT u32 (dmr: `e4a686e7` vs on-disk `68c80341` — likely the unidentified
rsc checksum), and the entry data is stored **obfuscated**. The obfuscation
seed is still the ON-DISK content key (deobfuscating the bundle entry with
0x68c80341 reproduces the disk PNG byte-exact), so the bundle-container key
field is NOT the seed. End-to-end test: `crates/byond-protocol/tests/live_rsc.rs`
(spawns DD on the rscworld dmr, downloads, gunzips, deobfuscates, verifies PNG).

**Native 22-byte hello + 47-byte binary login — FULLY DECODED (2026-12-24).**
The native 516 client sends a 22-byte type-1 hello payload
`[u32 ver=516][u32 sub=276][u32 T][u16 pad=0x1748][u32 build=1694][160×00]`
— note offset 12 is the **pad** = first expected TX seq (same semantics as the
190-byte hello; DD logs `BUG: Sequence number 1748 expected but 0 received`
and drops the login if the client sends the wrong seq). Key agreement is
IDENTICAL to our hello (key0 = T + (sub<<16) + ver, X-scan, kf = key0+X).
An earlier note here claimed hello/login formats were "generation-paired" —
that was WRONG, an artifact of sending seq=0 (pad mismatch) in the probes.
With the correct seq, our 190-byte hello + native login works and the native
hello + our login works; the two are independent.

The 47-byte login payload (plaintext on the wire, post-handshake-cipher):
```text
[ckey NUL][00][7e][13B blobA][4B nonce][22B blobB][00 00 00 00 00]
```
- ckey may be EMPTY (first byte 00 → guest login, name `Guest-<digits>`);
  a ckey login (`tester\0` + 00 + 7e + ...) also works and keeps per-file mode.
- `7e` is a load-bearing magic byte: any other value → type-0 error frame
  payload `0600` (error code 6) and close. (Verified: 00/01/05/3d/3e/41/7d/7f/
  fe all rejected, only 7e accepted.)
- **blobA/blobB are content-validated constants**: identical in every capture
  on this machine across DIFFERENT worlds (test world cc331701 + rscworld
  4103c868), so not world-derived; any mutation/replacement/truncation →
  error 6 or silence. They are replayable as-is (verified across DD restarts
  and both worlds). blobA (guest) = `cc5a2e893573d76d976cb5f600`. blobB (solved 2026-12-31, from fugue
  net/guest.cpp) = `7f`, 16 bytes that stand for the computer, `computer_id ^ 0x3c201960` as u32 LE, `1a`;
  computer_id = BYOND CRC-32 of the 16 bytes as 32 lowercase hex digits. The last of the 16 must not be 0.
  A guest is called `Guest-<computer_id>`. See `byond_protocol::identity`.
- The 4-byte nonce varies per client session but DD IGNORES it (zeroed/0xff
  replays both log in fine).
- Login handler: libbyond 0x35fc10 (dispatched from 0x3609c0 when conn state
  word[+0x34]==1 and frame type==0x1a). It reads ckey string (→ hashed into
  conn+0x3e0 via 0x2e3bb0 unless empty/'#'/'?'), one zero byte, length checks,
  then completes via 0x3604c0 → 0x3efae0.

**Per-file vs bundle 0x3c mode is keyed on the LOGIN, not the hello.** With
the native 47B login, C 0x3c payload `00000000` (4 bytes) → per-file 0x9f
announce (what the real client sees). With our legacy 31-byte plaintext login
(`tester\0 00000000 15 53527858 ...`, no 7e+blob), the same 4-byte request is
rejected with type-0 `0200` — but bundle mode (5-byte payload) still works.
So for 1:1-native behavior our client must send the native login (replay the
captured blob; synthesis needs the blob's checksum algorithm, still unknown).

**Per-file data frame format (confirmed from `/tmp/rsc_mitm1.pkl` + live Rust
e2e test).** After the 4-byte 0x3c query:
- S 0x9f announce: `[u32 rscKey][ffffffff][00000000][02000000][u8 01]
  [u32le entry_size][u8 83][filename NUL]['##action=load_rsc' NUL][00]` —
  filename is the RESOURCE (`fresh.dmi`), size is the bare ENTRY (297 B), not
  the whole .rsc.
- C 0x9f ack: same `[key][ffffffff][00010000][00]` as bundle mode.
- S 0x9f data: `[key][ffffffff][01000000][02000000][00000000]` + entry_size
  bytes of the resource obfuscated under the announced key (the announced u32
  IS the deobfuscation seed — `rscKey` LE = on-disk content key). NOT gzip;
  `RscData::resource_file()` distinguishes the two by the `1f 8b` magic.

**Rust wiring (done, live-tested).** `crates/byond-protocol/tests/live_native.rs`
runs the full native flow against a spawned DD on rscworld:
`ByondSession::connect_native` (compact 22B hello, shared `connect_with_hello`
path) → `login::build_native_login(b"")` (47B guest login) → 4-byte 0x3c →
per-file announce (`fresh.dmi`, 297 B) → ack → deobfuscate → PNG signature.
All protocol tests green (33 unit + 5 live e2e).

**High-level driver (Rust, live-tested).** `byond_protocol::driver::GameSession`
is the connection flow the GTK client will use:
`connect(addr, ckey)` (native hello + native login, captures the 0x0e rsc key
from burst1) → `fetch_rsc_bundle()` (0x3c 5B → announce → ack → plaintext
container) → `ready()` (0xb7) → `drain(quiet_ms)` returning parsed
`Event`s (`Output` / `WorldInfo` / `Datum{ref,type,var_stream}` / `Atoms` /
`Delta` / `Fps` / `Unknown`). E2E-verified against testworld
(`tests/live_driver.rs`): world info, output, fps(100), turf+mob datum
events, world cached on the session.

**Client resource cache** = `~/Documents/BYOND/cache/byond.rsc` (Linux/wine
path; NOT ~/.byond/cache). Container `[u32 total][01 83]` then per-entry
`[01 83][u32 X][u16 ??][u16 2d6b][u32 0][u32 len][name NUL][payload]` where
the payload is stored **verbatim as obfuscated on the wire**. Delete the file
to force a re-download. (X is a per-entry derived u32; not needed to parse.)

**0x72 world-info md5 field** = `d41d8cd98f00b204e9800998ecf8427e` = MD5 of
an EMPTY file for every world (semantics still unknown — it is not the rsc md5).

### Atom lists: s2c 0x07 (mobs) and 0x08 (objects) — SOLVED 2026-12-30

**This replaces every earlier note on 0x07 and 0x08** (AtomList, ViewerMove, AtomDelta, var-update and delete
frames, render burst): they are one format. Code: `byond-protocol/src/view.rs`.

`[u8 flags][header][10 sections][u8 more]`. A section is `[u8 count]` and that many records; every record starts
`[u32 slot][u16 atom id]`. An update of over 250 atoms is split: `more` = 1 means the next frame continues it.

| section | rest of the record |
|---|---|
| 0 | nothing: the atom left the view (its slot is reused) |
| 1 | `[u16 x][u16 y][u16 z]`, 0-based, y upward; all `ffff` for screen objects |
| 2 | `[u16 slot of the atom above it on the tile, ffff = top][u16 0]` |
| 3 | `[u8 dir]` |
| 4 | `[u32 datum ref]` (0x26 appearance) |
| 5 | `[i16 pixel_x][i16 pixel_y][i16 pixel_w][i16 pixel_z]` |
| 8 | `[u16 n]` n x `[u8 type][u32 ref]` vis_contents |
| 6, 7, 9 | only ever seen empty |

Header of 0x08: flags 02 and 04 add one u16 each. Header of 0x07, by flag (corrected 2026-12-31, Pingle; the full
layout is from fugue, proto/dec_s2c_0007_worldstate.cpp; the sight fields and kind 0 checked live, `view.rs::captured_sight`):

| flag | what |
|---|---|
| 02, 04 | `[u16][u16]` for x, for y; if either, then the eye: `[u8 kind]`, for kind 0 (client.eye is not our mob) `[u8 type][u32 ref]`, then `[u8 mode][u32][u32][f32 glide_size][f32 step_size = 32]` `[u16 eye x][u16 eye y]` |
| 08, 10 | left, bottom tile of the screen |
| 20 | `[u8 mob.sight]`, if it fits in a byte |
| 40 | a value (`04` + 8 bytes seen) |
| 80 | `[u8 which]`: 01 `[u8 see_in_dark]`, 02 `[u8 see_invisible]`, 04 `[u32 mob.sight]`, 08 8 bytes, 10 4 bytes, 20 client.pixel_x/y/w/z, 40 8 bytes |

Sight, see_in_dark and see_invisible are told at login (also when 0) and at each change. Nothing is held back: the server sends all atoms
on the screen, also behind walls, in the dark or invisible (an object with `invisibility = 60` came as usual). **The client hides them**: see
"Line of sight" in STATUS.md. The opaque flag is bit 1 of `bits` in the 0x26 appearance of turfs, objects and mobs alike.
0xf1 can end in `[u16 n]` n x `[u32 area index][u32 datum]`, like 0x20: areas that are new or look different; also with no tile at all.
Our own mob is an ordinary record here; 0x71 says which.

**The header's eye is 0-based: DM coordinates are wire + 1 on both axes** (proved 2026-12-31, differential, one world at a time):
re/statusworld logged `POSLOG login=5,5,1` / `pos=5,5,1` / `gon=5,6,1` / `pos=5,6,1` (DM `src.x/y`) while the client's parsed eye
read (4,4) then (4,5); re/walkworld spawned at (3,3) with eye (2,2)..(6,2) and (8,2) after six east steps.
No MAPHEIGHT flip on y (walkworld is 40 rows; eye y tracked dm y − 1). This is evidence for the header field; the record coordinates
below were proved separately by `examples/viewcheck.rs`. The ss13-client status bar shows DM coordinates (eye + 1).

**The screen origin (flags 08/10) moves per axis, only when it changes, and only while unclamped** — walkworld
(40x40 static dmm, view 7, DD 516.1694, :52127, 2026-12-31), walking east from (3,3):

- While the eye was (2,2)..(6,2) (0-based) every 0x07 had flags `03`: no origin at all — the screen's left edge
  would be negative, so none is sent. At eye (8,2) the first origin frame arrived: flags `0b`, origin x = 1
  = eye_x − 7 (eye centred on a 15-wide screen). Raw: `0b0800080001030602…42080002000100000100…`
  (unit test `walkworld_origin_frame_is_x_only` in view.rs).
- Every origin frame during the walk had flags `0b` — **x carried, y not**: y stays at the clamped 0 near the map's
  bottom edge and DD only sends an axis when it moves. `View.origin_axes` now records which axes a frame carried, so
  the client anchors to an origin axis only when it is real (an uncarried axis keeps the parser default, which is
  not an edge).
- The screen size is not in any frame we parse: `2 * (eye − origin) + 1` per axis while centred (15 here; Goonstation's
  login frame gives 19 wide). The client keeps the largest seen per carried axis. At a clamped edge the derived size
  only ever shrinks, so the maximum is safe; a right-edge clamp would overshoot — not yet seen, open.
- In the same 8 steps **no 0x61/0x14 floor frame arrived**: the floor entering view arrived as ordinary 0x08
  turf-atom records + 0x26 datums (the view atom count went 11 → 12 → 7 as atoms entered and left). The likely
  reason is that the initial 0x61 window (0x3e says 21x21, origin unverified) already covered the walked path, but
  that is not proven. gridcheck's 0x61/0x14 verification was on a different (dynamic) world; do not
  mix the two up.

Checked: `examples/viewcheck.rs` against a world with 60 wandering mobs and 200 objects being picked up and dropped:
228 atoms right, 0 wrong, 0 missing, no frame left over. Not proven: pixel_z (section 5), sections 6, 7 and 9,
the meaning of the 17 and 20 byte blocks, and whether 20 and 40 occur apart.

#### The boarding-transition 0x07: rejected, bytes kept for Claude (2027-01-01)

The first 0x07 sent after the eye moves onto a mob that is INSIDE an obj (a rider boarding a pod,
re/vehworld on DD 516.1694) does not fit the header above. Captured, 53 bytes:

    07 05 00 06 00 05 00 06 00 00 02 00 00 00 00 30
    06 00 00 00 00 00 00 00 00 00 00 00 00 00
    00 42 05 00 05 00 01 00 00 00 00 01 00 00 00 00 00 00 00 00 00

flags 0x07 -> two x/y pairs at bytes 1..8: mapX=5 eyeX=6, mapY=5 eyeY=6 (0-based; the rider at DM
(6,6) inside the pod) — the pairs themselves agree with the solved layout). But the `42` marker sits
at byte 31, not byte 26 (1 + 4*2 + 17): the region before `42` is 22 bytes where
every captured good 0x07 with the same pair count carries 17 (fixtures 0xdf and 0xcf, both two
pairs; WALK 0x0b, one pair, 42 at 22). The five extra bytes are `00 02 00 00 00` + a shifted tail;
one sample cannot say whether they are a record (fugue's dec_s2c_0007_worldstate.cpp prologue —
[kind u8] + [eyeType u8][eyeValue u32] + [viewMode u8] + 2 x u32 + 2 x f32 + 2 x u16 — does not
line up with them either) or a longer variant of the 17-byte block. Not guessed. The parser rejects
the frame (view unchanged, the old eye kept — what the window shows); pinned by
`byond_protocol::view::tests::boarded_transition_frame_is_rejected_until_decoded`.
Consequence, seen in re/vehworld/veh_check.sh: the camera does not follow into the pod until the
next accepted 0x07; every other vehicle property (facing, glide, landing) is unaffected.
  2027-01-01 update: differential eye-target captures (re/eyeworld — eye onto POD/POD2 vs onto the
  mob, one variable at a time) are under STATUS "## For Claude"; they show the region before `42`
  is **not a fixed 17 bytes** across frames (the boarding frame's 22 vs the good fixtures' 17).
  The decode, the parser fix and its unit tests remain Claude's (new-wire-format RE is his lane);
  a view.rs decoder started this round was reverted, so the rejection test above still stands.

#### OLD, superseded by the section above: 0x07 / 0x08 atom lists — differential RE results (verified 2026-12-24)
Six live captures with atoms moved/placed/removed pinned down the geometry:
- **Coordinates are stored as (x−1, MAPHEIGHT−y)** in 0x07 records — 0-based
  with the origin at the BOTTOM-left (BYOND flips the dmm's top-down rows
  internally). Verified on a 10-row map: NPC (2,2)→(1,8), (4,6)→(3,4),
  (6,4)→(5,6), (8,3)→(7,7), (1,1)→(0,9), (5,8)→(4,5).
- **0x07 = viewer + in-view atom list.** Layout: `[u8 0xe7][u16 x−1][u16 c][u16
  y−1][u16 c]` header where the viewer (own mob) coords are display-style
  (x−1, y−1) and `c` is a constant 0x0005 (NOT world.view — changing it didn't
  move; semantics unknown). Fixed property sections follow (incl. a unique
  `ff ff ff ff` marker at offset 0x3c), then the entry section:
  `[u8 00][u8 count][u8 00 ×4]` + `count` × 12-byte records
  `[u16 idx][u16 x][u16 y][u16 0][u16 seq][u16 0]`, idx 1-based.
  **RECORRECTION (2026-12-24)**: the record's field-4 is a **1-based per-frame
  record sequence**, NOT a repeat of idx. The original all-equal sample made
  them look identical; the dmdiff 181B frame (= 75+53×2) proves it: rec0 =
  viewer idx=1 seq=1 display(2,2), rec1 = mob idx=14 seq=2 display(4,4) —
  idx ≠ seq, and the viewer was the FIRST entry, not the last. Parser now
  validates only idx/x/y + the 75+53·count length invariant.
  Verified across captures: total length = 75 + 53×count; entries are in
  **descending datum-ref order**; **the LAST entry (idx = count) is the viewer's
  own turf, stored display-style (x−1, y−1)**; entries 1..count−1 are the other
  view atoms (dmm mobs) in internal (x−1, H−y) coords. Each atom adds exactly
  53 bytes. (Caveat: entry order/idx↔seq pairing varies — see the correction
  above; do not rely on viewer=last.)
- **0x07 property region = 4 parallel arrays** (after the 12-byte records),
  one entry per atom record idx (1..count), each array introduced by tag
  `00 01 00` (0x08) / `00 02 00` (0x07), entries ~10 bytes
  `[u16 value][u16 0000][u16 idx][u32 0]`-ish. Observed arrays:
  A1 = all `ffff` (none — semantics unknown, maybe parent/screen loc),
  A2 = `02` + small per-atom value, A3 = **datum ref of the atom** (verified:
  creation-frame A3 values equal the 0x26 refs of the new atoms), A4 = zeros.
  Total region = 41×count + 5 bytes.
  ANOMALY (pending): one capture with custom-named atoms produced records
  (2,3,7),(3,4,7),(4,4,4) with idx fields 2,3,4 while count=3 — doesn't fit
  either coord convention; needs a controlled re-capture.
- **0x07 in-view AtomList = mob channel (partially SOLVED 2026-12-25)**:
  beyond viewer position + 12B records, the 41-byte property chunks per
  entry carry `[u16 entry_idx][u32 datum_ref]` pairs — early copies hold
  `ffff` placeholders, later copies the real refs (parallel-array layout;
  take the LAST plausible match). This joins each in-view mob to its 0x26
  datum → the client renders mobs (verified live: two mobs at display
  (4,4)/(3,3) drawn from refs 0x15/0x13, blue marker sprites in the PNG).
  Entry `idx` is a per-frame enumeration (viewer 1, mobs 14, 15…) and —
  **SOLVED 2026-12-25** — it IS the join key for mob MOVE frames: 0x07 mob
  move records carry this same idx directly (live-verified on port 51681:
  mobs at idx 14/15 moved to display (1,4)/(4,0) and the client relocated
  them via `nn == 0x8000|idx` synthetic match; PNG pixel-verified). The
  earlier "mob moves carry nn = idx + 18 / 0x20" claim came from a stale
  capture and is superseded. The viewer entry must be skipped in the join
  scan (its `01 00` patterns join garbage refs); identify it by coords ==
  frame-header viewer coords.
  Coordinate convention: non-viewer entries store DISPLAY coords (x−1,
  y−1) — verified on BOTH the 6×6 and a 12×12 dmdiff map (mob map (5,5) →
  stored (4,4) in both). The earlier 10×10 NPC-capture "MAPHEIGHT−y flip"
  conclusion is superseded/likely a misreading of that world's setup.
  (The gen-leak AtomList captures showed idx values 14,15,33,34,52,53 —
  one enumeration slot pair per login generation; the idx→mob identity is
  stable per generation, so a reconnect's fresh AtomList re-bases the join.)
- **0x08 = atom delta frames, DISPLAY coords (x−1, y−1)** (NOT map-flipped —
  different convention from 0x07 records!). Verified: obj created at (2,2)
  → record (1,1); moves (5,6)→(4,5), (4,5)→(3,4), (6,5)→(5,4).
  - **Creation frame**: `[u16 0001][u16 count][u8 00][u16 0000]` + count×12B
    records `[u16 idx][u16 x−1][u16 y−1][u16 0000][u16 idx][u16 0000]` +
    property arrays (above). Empty creation list = 12B `0100000000000000
    00000000`.
  - **Move frame** (atom `x.loc = ...`, SOLVED 2026-12-25, probes 51656–
    51664): `[u16 0001][u8 count][u8 X][u32 00000000]` + `count` × 12B
    records `[u16 idx][u16 x_disp][u16 y_disp][u16 0000][u16 ?][u32 0]` +
    tail. Corrections to the earlier guess: the count is a **u8** at offset
    2 (byte 3 is a per-frame `X` that tracks the first record's /obj handle
    in solo obj frames — vbase=0, vcolor=4, vplane=7 — and 0x2 in mob
    frames; reading [2..4) as u16 misparses those). The record's `idx`
    field **IS the atom's `nn`** (verified: vbase nn=2→2, vcolor nn=6→6,
    vplane nn=9→9, batch 2&6); x/y are destination DISPLAY coords. Mob move
    records on 0x07 instead carry the AtomList enumeration idx (see above).
    Shapes: solo move → 34B; solo move onto an occupied tile → 44B; multiple
    moves in one DM
    tick → ONE frame, `count`=N, records back-to-back (66B for 2). **Mob
    moves ride 0x07** (not 0x08) with the identical grammar. Moves during
    world init produce no frame (the burst carries the new position).
    - **44B occupied-move tail — PARTIAL (2026-12-25)**: not a fixed "+10
      tail". Controlled probes (ports 51688/51689): the extra bytes encode
      occupant identity, but the layout varies by mover type. 0x08 vbase→
      vcolor(6) tile: post-`ffff` tail `u32 4, u32 6` = (occupant handle,
      occupant nn) with handle = nn−2. 0x08 vdird(4)→vdesc(12) tile: `u32
      10, u32 12, u16 2` — same (handle, nn) pair + extra u16. 0x08
      vglide→valpha(5): DIFFERENT shape — 8 bytes `u32 5, u32 9` inserted
      BEFORE the idx-echo/`ffff` block, nothing after. 0x07 mob mover:
      `u16 1, u32 2, u32 2` pre-echo. Record `seq` u16 also shifts (2 on
      occupied frames vs 1 on solo). Exact grammar unresolved; NOT needed
      for rendering (stacks already drawn in layer order) — revisit only
      if stacking visuals prove wrong vs official client.
    Moves OUT of client view send a DELETE frame instead. Client applies
    moves by nn → relocate across cell buckets (verified live: host nn=16
    → (5,5)).
  - **Var-update frame** (runtime `atom.var = v`, SOLVED 2026-12-25 — see
    the dedicated section below for the full grammar): `[u8 01][u8 n_del]`
    + optional delete records + zero-run + sub-update records
    `[u8 01][u32 handle][u16 atom_id]` + per-record payload + zero tail.
- **0x08 RenderBurst s2 section correction (2026-12-24)**: the s2 record's
  middle field is NOT always 0xffff. In the original N=12 capture all 12
  records were `ff ff`, but accumulated-state captures (N=36/48/60) carry
  12,13,14,… per record with only the last `ff ff`. Semantics unknown
  (varies per atom, uncorrelated with datum ref); excluded from parser
  validation. All other sections (s1 BE positions, s3 dir, s4 datum refs,
  s5 pixels) validated at N=60 / 3192 bytes.
- **0x08 atom-DELETE frame (SOLVED 2026-12-25)**: `del atom` sends
  `[u8 01][u8 count]` + `count` × `[u32 handle][u16 atom_id]` + 10-byte
  tail. `atom_id` is the SAME internal atom id as a RenderBurst record's
  `nn` (verified across five identical captures: deleting the atom with
  nn=19 yields id 19; a two-atom delete yields both ids in one frame).
  `handle` is a 0-based creation-order index over `/obj` instances only
  (mobs/turfs/areas get none) — earlier captures only ever deleted objs
  preceded by exactly 3 non-obj atoms, which made it look like `nn − 3`.
  Client maps deletes by `nn` and removes matching RenderBurst atoms
  (verified live: burst 17 → delete [19] → 16 rendered).
- **0x08 runtime VAR-UPDATE frames (SOLVED 2026-12-25, ~15 differential
  probes)**: `atom.var = v` sends one frame of shape
  `[u8 01][u8 n_del]` + `n_del` × delete-records + **zero-run** +
  sub-updates + zero tail. Each sub-update = `[u8 01][u32 handle]
  [u16 atom_id]` (handle = 0-based /obj creation index, < nn; atom_id = nn)
  + payload:
  - **datum-carrying vars** (density, dir-ref, icon_state, name, alpha,
    layer, plane, color, glide_size, desc, opacity — everything in the 0x26
    datum): server FIRST re-sends the atom's full 0x26 datum with a NEW
    datum ref, then `[rec][u32 new_ref]`. Zero-run = 3 bytes. 22B total
    for one var.
  - **pixel_x / pixel_y**: `[rec][i16 pixel_x][i16 pixel_y]` — BOTH
    coordinates always sent (current values, even if only one changed); no
    0x26 re-send. Zero-run = 4 bytes. 26B total.
  - **dir**: `[rec][u8 new_dir][rec][u32 new_ref]` — the u8 dir value AND
    a datum rebind (dir rides in the datum too). Zero-run = 2 bytes. 29B.
  - **combined changes** (two vars same tick): ONE frame, one sub-update per
    var, datum-carrying first (observed `[rec][u32 ref][rec][u32 pixel]`,
    36B). Deletes combine too (`del tmp2` + `alpha=200` → one 28B frame:
    delete-record + 3-zero run + var sub-update).
  - **Rebind-vs-pixel disambiguation** (parser emits raw `U32`): rebind
    refs are monotonically newer than every datum ref known at the last
    render burst AND arrive in a 0x26 frame just before; pixel values never
    do. Client rule: `v > baseline && v ∈ fresh_refs` → rebind, else pixel.
  - Client applies: rebind swaps the atom's `datum_ref` (re-render with the
    fresh datum), dir sets `atom.dir`, pixel sets `atom.pixel_x/y`.
    Verified live: `pixel_x = 20` shifts the sprite exactly +20px in `--out`
    PNGs; overlays correctly RIDE the owner's pixel offsets (BYOND anchors
    them to the atom's rendered position).
- **OVERLAY ADDS (SOLVED 2026-12-25, parsing + client compositing)**:
  `host.overlays += image` re-sends the host's full 0x26 datum stream with
  the overlay list embedded, plus a count=0 0x08 var-update frame, plus the
  image's own 0x26 frame. Overlay list section sits between the `[i16 ffff]`
  marker and the layer f32 in EVERY atom frame:
  `[u32 0][u16 overlay_count][count × u32 image datum ref][u16 0]`.
  The image datum frame (family byte **0x00**, empty name) carries render
  material: one extra `u8 00` after the family (and no `[u16 0000]` before
  w/h, so the fixed segment shifts one byte left), layer = **-1.0**, and a
  tail block instead of TLV extras:
  `[u8 00][u8 flags2][u8 02][u16 0][i16 pixel_x][i16 pixel_y][u32 0]
  [opt u32 RGBA color][u8 01][u8 80]` — flags2 = 0x88 base, **+0x40 iff a
  color is set** (color slot present then). Verified byte-exact against
  three overlays with pixels (4,−4)/no color, (−7,9)/red, (13,−20)/
  #00ff0080. Client renders overlays over the host with BYOND multiplicative
  color semantics (first list entry on top → iterate refs reversed);
  pixel-perfect verified in `--out` PNGs (sprites land at host tile +
  pixel offset, tinted blends at alpha×color-alpha).
  NOTE: overlay icon state lookup falls back to the first state when the
  dmi has no state table (raw-PNG dmis in dmdiff) — real SS13 dmis have
  proper state lists, so this only affects test-world visuals.
- **DM probe timing gotcha**: BYOND `spawn(n)` is n DECISECONDS (spawn(4) =
  0.4 s, not 4 s!). World mutations from probe code arrive INTERLEAVED with
  the world-init frame stream — clients must absorb every frame during
  init, never assume init ordering or completion.
- objs/mobs created via DM code do NOT appear in 0x07's entry list (only dmm
  placement + viewer do); they stream via 0x08 instead. Atoms moving within
  view generate 0x08 deltas — 0x07 is NOT re-sent. `del atom` produced no
  frame in capture window (pending).

#### 0x26 datum streams — FULLY DECODED (byte-exact, re-verified 2026-12-24)
Decoded via one-attribute-at-a-time test worlds (recipe below); now
implemented + unit-tested in the client at
`client/crates/byond-protocol/src/datum.rs` against verbatim captures.
**The first string after the ref is the instance NAME, not the type** (the
type family is the single char later in the header). Byte-exact layout
(offsets within the fixed segment given after the family byte):

```
[u32le ref]
[instance name NUL]                ; default = type short name ("base", "turf", ...)
[u8 00]
[i16 icon_file]                    ; .rsc file-list index; 0xffff = no icon
                                    ;   (client & area datums always ffff)
[u16 0000]                         ; reserved, always 0
[icon_state NUL]                   ; "" when default
[u8 family]                        ; 'o' obj, 'm' mob, 't' turf, 'a' area, 'c' client
; ---- fixed segment (34 bytes min), offsets from here ----
; +0   u16 0000
; +2   u16 icon_w                  ; LE; 0x0020 = 32
; +4   u16 icon_h
; +6   4 × 00
; +10  u8 dir                      ; 1=N 2=S 4=E 8=W 16=NE 32=SE 64=NW 128=SW; default 2
; +11  u8 flags                    ; bit1(02)=density, bit2(04)=has icon; area=0x0c
; +12  u8 dir_explicit             ; 02 iff dir explicitly set (else 00)
; +13  4 × 00
; +17  u8 01
; +18  i16 ffff
; +20  8 × 00
; +28  f32 layer                   ; area 1.0, turf 2.0, obj 3.0, mob 4.0, client 0.0
; ---- tagged extras (TLV) to end of payload ----
; each: [u8 00][u8 var][payload]
;   var 0x00: (no payload)          ; plain terminator
;   var 0x02: 1 byte                ; area: value 0x01
;   var 0x10: f32 glide_size        ; glide 8 → 00 00 00 41
;   var 0x40: u32 RGBA              ; color+alpha (alpha 128 → ff ff ff 80;
;                                   ;   #ff0000 → ff 00 00 ff)
;   var 0x80: [02][00][00][plane][00] ; plane 3 → 02 00 00 03 00
```
Verified differentials (each a separate DD world, one var changed):
- icon file: `b.icon='fresh2.dmi'` → header i16 = 1 (blank.dmi = 0). Icon ids
  are **rsc-file indices** in .dme reference order.
- `pixel_x/pixel_y` produce NO 0x26 change — pixel offsets ride in 0x08
  only. `desc` and `opacity` DO stream (each change re-sends the datum with
  a new ref + a var-update rebind frame; verified 2026-12-25 — an earlier
  note claiming otherwise was a capture-window artifact).
- density: obj 0 → flags 04, obj 1 → 06; turf 1 → 06, turf 0 (tname) → 04.
- dir: all of 1/2/4/8/16/32/64/128 land raw in the dir byte; the following
  byte is 02 for every non-2 dir, 00 for default 2.
- plane: `h.plane=5` → 0x80-tag payload `02 00 00 05 00` (plane at payload+3).
- Var update mechanism: changing a datum-carrying builtin var at runtime
  sends a NEW 0x26 frame (full re-serialized stream, new ref) followed by a
  0x08 var-update frame carrying the new ref (grammar SOLVED — see the
  "runtime VAR-UPDATE frames" bullet above). Pixel offsets ride in 0x08
  only; no incremental var-delta frames observed.
- Custom DM vars (`var/myint`, `var/mystr`) are NEVER synced to bare clients —
  builtins only. Accepted: our client need not implement custom-var sync.
- 0x20 frame `00000000 ffffffff 62 01 000000 000001 000000` accompanies the
  first turf stream (map-block marker, `62` = dmm symbol 'b'); 0x61 small
  frame similar (map/area binding, pending full decode).

#### 0x08 atom render-state frame — FULLY DECODED (re-verified 2026-12-24)
Map-load burst `[u16 1][u16 count=N]` (LE header) then five parallel record
sections over N atoms. **Total length = 53×N + 12** (per-atom record bytes:
12+10+7+10+14 = 53). Implemented + tested in
`client/crates/byond-protocol/src/atomlist.rs` (`RenderBurst`). Record tails
carry a per-record sequence 1..N (NOT a repeat of the atom index); `nn` is
BYOND's internal atom id (observed 2..N+1). X/Y are display coords
(actual − 1). Section offsets for N atoms:

```
header  [0:4]    u16 1, u16 N                (LE)
s1  @4           12B rec × N — 6 × u16 BIG-ENDIAN: [0][nn][X][Y][0][seq]
pad  (4B)
s2  @4+12N+4     10B rec × N (LE): [u16 nn][i16 field][u16 0][u16 seq][u16 0]
                 (field NOT always -1 — see correction note above; do not
                 rely on it)
pad  (1B)
s3               7B rec × N (LE): [u16 nn][u8 dir][u8 seq][u16 0][u8 0]
pad  (1B)
s4               10B rec × N (LE): [u16 nn][u32 datum_ref][u16 seq][u16 0]
                 (atom index → 0x26 datum ref table)
pad  (1B)
s5               14B rec × N (LE): [u16 nn][i16 px][i16 py][u16 0][u16 0][u16 seq][u16 0]
tail (1B)
```
Quirks: s1 is the ONLY big-endian section; s5's seq field is 1..N except the
LAST record which carries 0. Verified differentials: dir=4 obj shows 04 in
s3; pixel (10,−5) obj shows 0a/fffb in s5; s4 refs matched all 12 objs.
Delta/move frames keep their simpler shapes (see `AtomDelta`); runtime
var-update/delete-mixed frames are parsed by `AtomVarFrame`.

#### Per-file 0x3c query = missing-resource BITMAP (verified 2026-12-24)
**WRONG, see "Interface frames": the 4 bytes are a resource id (2026-12-30).**

The 4-byte 0x3c payload is a bitmap of resources the client ALREADY HAS; DD
responds with the first file whose bit is clear:
- payload `00000000` → announce blank.dmi (rsc entry 0) + data frame.
- payload `01000000` (has entry 0) → announce fresh2.dmi (entry 1).
Per-file announce: 51B `[key][ffffffff][00000000][02000000][01][size][83]
[filename NUL][##action=load_rsc][00]`; the announced KEY is the per-entry
content key (blank cc331701 vs fresh2 f8a266ec in the same world) — data
frame deobfuscates under that key. Iterate: set bit i after receiving entry
i, re-query, until DD stops announcing.
**Bundle-mode (5B) 0x3c ships only SOME files** (observed: blank.dmi only,
even when the rsc had a second file used by a runtime icon assignment) —
for full icon coverage drive per-file mode instead.

**TERMINATION QUIRK (verified 2026-12-24, live):** when the bitmap says
"have everything", DD answers the 4B 0x3c with a **generic 0x00 ack
`[00 00]`-style frame (observed payload `[02 00]`)** instead of an
announcement — that ack is the loop terminator. **BUT a "nothing missing"
query sent BEFORE `READY` poisons the session**: DD acks and then NEVER
answers the subsequent READY (no world-init burst at all; socket stays
open). Live-proven both ways. **Client rule: send READY first, then run
the per-file iteration** (the world-init burst then interleaves with the
scan and must be buffered, not dropped — implemented in
`GameSession::fetch_rsc_files` + `GameSession::pending`).

#### Official-client parity check — our client == real 516 client (2026-12-24)

Drove the **real Windows 516.1694 dreamseeker.exe** (wine,
`byond-win/byond/bin/`) against dmdiff through a raw TCP relay
(`re/scripts/relay.py PORT TARGET DUR OUT` — writes OUT.cs / OUT.sc), then
decoded the capture with `re/scripts/decode_byond_capture.py OUT` (reuses
the handshake key derivation: key0 = T + (sub<<16) + ver from the plaintext
22B hello; final = key0 + X from the type-1 response spin loops).
Fixtures preserved: `re/scripts/fixtures_realclient.{cs,sc}`.

Findings:
- **C→S framing (native flow): `[u16 seq BE][u16 type BE][u16 len BE][enc]`
  on every frame INCLUDING the type-1 hello** — no wait: the hello frame is
  `[type=0001][len=0016][22B plaintext]` with **no seq**; seq appears only
  from the login frame onward, starting at the hello's `pad` value (0x6aaa).
- Official client conversation on dmdiff: hello → handshake → login →
  READY → world-init burst → (after ~800 ms) client sends
  **0x0b `[00000000]`, 0x0d `[7f 00]`, 0x19 `[]`, 0x0b `[01000000]`**;
  server replies 0x09 `[00000000][05000000][00]`, 0x18 `[]`,
  0x09 `[01000000][14000000][00]`; then 0x00 `[00 00]` keepalive acks.
  Those four C→S frames + 0x18/0x09-second shapes are new (semantics
  pending — possibly view/permissions handshake; they do NOT unlock map
  streaming, see below).
- **TIMING OF THE FOUR-FRAME HANDSHAKE (verified 2026-12-24)**: DD only
  *serves* 0x0b/0x0d/0x19/0x0b while/at the end of world-init. Our client
  sends them **immediately after READY** (driver `post_ready_handshake`)
  and receives the **exact same** 0x09 `[0,5,0]` / 0x18 `[]` /
  0x09 `[1,20,0]` reply conversation as the official capture. Sent later
  (after init has gone quiet), DD accepts the frames but never answers.
  Client rule: fire the handshake right after READY and **absorb every
  frame in that window** — the world-init datum/burst frames ride the same
  window and must not be dropped (that bug showed as "0 cells" in the live
  viewer).
- **Test-world hygiene note**: diff.dm's `Login()` `new`s 12 renderable
  atoms per connection and never deletes them, so 0x08 frames GROW with
  each client connection (648B/N=12 → 2556B/N=48 → …). Restart DreamDaemon
  between A/B comparisons; otherwise accumulated state masquerades as
  protocol regressions.
- **The official client receives EXACTLY the same world content our client
  does** (same 18 datum frames, same 648B 0x08 burst, same ~2.3KB total).

#### Map tiles (floor) — DECODED & LIVE-VERIFIED (2026-12-30)

- `0x3e` `[u16 map w][u16 map h][u16 window w][u16 window h]...`; the window is clipped to the map. Later fields look like view sizes (15, 11), not proven.
- `0x61` `[u16 x0][u16 y0][u16 z][tiles]`: turf datum refs for the whole window, bottom row first, 0-based.
- `0x14` same layout, sent after enough steps: only the tiles that were outside the old window.
- `0xf1` `[u16 n]` n x `[u32 y*map_w+x][u32 turf datum][u32, 0 so far]`: a turf changed.
- `0x20`: areas over the same window or strip, no header, then `[u16 n]` n x `[u32 index][u32 area datum]`. Read by hand from captures, no parser yet.
- `tiles`: u32 refs; `ffffffff n` repeats the last ref n + 1 more times.

Proof: ten worlds differing only in floor; examples/gridcheck.rs walked all 8 directions on a patterned 60x60 map, 6348 tiles compared, 0 wrong. Not tested: z-level changes, teleports. Code: `grid.rs`, `Event::Tiles`.

#### c2s 0x02 command frame — DECODED & LIVE-VERIFIED (2026-12-30; replaces the "key event" reading below)

**0x02 is not a key event.** It is the general "do this" call for moves, verbs
and mouse clicks. Fields C and D are a typed reference, and the
"submessages" are typed arguments. `KeyDown`/`KeyUp` do not exist in BYOND
(no such string in libbyond.so); in re/dmdiff/diff.dm they are user procs the
engine never calls. Keys reach a server as VERBS: the skin (.dmf) macro
`Any` runs `.keydown [[*]]`, a normal verb with a text argument.

```
[u16 kind][u16 id][u8 ref type][u32 ref][u8 argc][argc x arg]     (LE; id is u32 if the 0x7fe4d0 flag is set)
arg: 00 [u8 ref type][u32 ref] | 01 [f32] | 02 text NUL | 03 file upload {u16, u16/u32 rsc idx, name NUL} | 04 text NUL
```

| kind | id | meaning | status |
|---|---|---|---|
| 0, 1 | dir | move | live (0) |
| 2 | proc number | run a verb; ref = its src | live |
| 3 / 4 | 0 | Click / DblClick on ref; args location, control, params | live |
| 5, 6, 8 | 0 | other mouse events (events 0x90, 0x91, and 0xac/0xad enter/exit) | from code only |
| 7 | event no. | mouse events with every argument (ids 9, a, 90-93, f3, 10a) | from code only |

Ref types (0x3422f0): 0 null, 1 obj, 2 mob, 3 turf (packed position, see
"Click frames" below), 4 area, 5 resource, 6 string id, 7 ?, 8 the sending
client, 9 ?, 10 number. Live: 0, 1, 2, 3, 8.
Dispatch 0x34b6b0 (table 0x686a44, then 0x686a68 by kind-3); verb arguments are
checked against the verb's own argument list, and a mismatch is dropped silently.

**Verb names reach the client with `_` turned into a space** (2026-12-31, re/statusworld): a DM `verb GO_N()`
is announced by 0x11 as `name="GO N"` (captured payload `0200 474f204e00 0000 ff00 2400`, framedump vs DD
516.1694; unit fixture `V_GO_N` in command.rs). **Fixed 2026-12-31**: `VerbDef::matches` now treats `_`, `-`
and space as interchangeable word separators, so the DM spelling `GO_N` (and `go-n`, `GO N`) all select the
verb; verbs are sent by id, so this only picks which verb a typed line runs. Live: `--play` with
`--cmd 9:GO_N` against statusworld → `POSLOG gon=5,6,1` on DD stdout and the status bar 5,5 → 5,6.
The verb panel was never affected (it sends the id). How the real client types multi-word verbs: still
unknown — not guessed. (re/statusworld's move verb is `GO_N` again; `status_check.sh` now exercises the
typed underscore name.) Goonstation relevance: 203 verb paths under goonstation/ contain `_`
(`abandon_mob`, `change_name`, …), all announced with spaces — before this fix none of them were typeable.

#### Click frames (kind 3/4) — DECODED & LIVE-VERIFIED (2026-12-30, re/chatworld :51840)

A Click is a 0x02 with `kind=3` (DblClick `kind=4`), `id=0`, `src` = the clicked
atom's typed ref, and up to three typed arguments in this order:

```
arg0 = location  (tag 00 ref, or tag 04 text)   -> DM Click(location, ...)
arg1 = control   (tag 04 text)                  -> DM Click(..., control, ...)
arg2 = params    (tag 04 text)                  -> DM Click(..., ..., params)
```

Proved by differential capture against DD's `Click()`/`OBJCLICK`/`TURFCLICK`
logs (each frame sent once, fresh connection, DD stdout read back):

- `src=Obj(0)` bare (argc 0) → `OBJCLICK TESTOBJ … loc= ctrl= params=` (all empty).
- `src=Obj(0)` `[Ref(Null), "north", "p"]` → `loc= ctrl=north params=p`.
- `src=Obj(0)` `["north"]` (one arg) → `loc=north` — args fill location first.
- `src=Mob(0)` → the player's own `Click()` fired; `src << "…"` came back as 0x27.
- `src=Null` (ref type 0) → **silent**: DD drops a click with no src atom.
- `kind=4` (DblClick) on an atom with no `DblClick()` proc → silent (not an error).

`location` may itself be a typed ref: `[Ref(Mob(0)), …]` logged
`loc=Guest-1234567890`, `[Ref(Obj(1)), …]` logged `loc=MOBTEST`. A null
location is accepted as either `ffffffff` or the `Ref::Null` wire value
`0000ffff` — both log `loc=` (empty).

**Turf refs (type 3) — packed position, proved:** `ref = ((y-1) << 16) | (x-1)`
for map coords; three asymmetric clicks resolved exactly (packed `(5<<16)|2`
→ turf (3,6,1), `(2<<16)|5` → (6,3,1), `(5<<16)|5` → (6,6,1)). In BYOND's
display coords (minus 1) this packs directly: `turf_ref(x, y) = (y << 16) | x`.
**NOT PROVEN — z level:** bits 24-31 set to 1 (z=2 on a one-z world) are
silently dropped, which is *consistent* with a z byte there but a one-z world
cannot distinguish it. Goonstation is multi-z: capture a real click across z
before relying on this. Code: `byond_protocol::command::{turf_ref,
turf_ref_tile, click}`, `GameSession::send_click`.

**Where the numbers come from (s2c):**
- `0x11` verb definition: `[u16 id][name NUL][desc NUL][category NUL][u8 range][u8 src mode][flags][u8 argc][argc x (u32 type mask, 2 bytes scope)]`.
  flags: 1 byte, or `80`, a byte with 0x80 set, 4 more bytes (`set instant`). Bits 01 hidden, 20 category=null, 40 popup_menu=0.
  Masks: mob 1, obj 2, text 4, num 8, file 10, key 40, null 80, icon 200, sound 400, message 800, anything 1000, color 20000.
  Scope: `7d 01` default, `7f 10` "in world", `00 40` a list (the choices are not in the frame).
- `0x26` datum: after `[i16 ffff]` comes `[u16 0][u16 verb count][ids][u16 overlay count][refs][u16 0][f32 layer]`.
  Until this date the parser required verb count = 0 and DROPPED every datum with verbs.
- `0x71` `[u32]` = our own mob's ref. `0x09` = `[u32 mob ref][u32 datum ref][u8]`.

Code: `byond_protocol::command`, `GameSession::run_command("say \"hi")`, `my_verbs()`, `send_command`; try it with `examples/say.rs PORT 'say "hi'`.

#### Interface frames — DECODED (2026-12-30, by Pingle)

Found by one DM call per marker against DreamDaemon 516.1694; replies read from
libbyond's client-side senders and accepted live (`tests/live_ui.rs`). All 509
interface frames of the Goonstation start-up capture fit these layouts. `z` = NUL-ended
text, numbers little endian. Code: `byond_protocol::ui`.

| s2c | layout | DM |
|---|---|---|
| 0xaf | `[dmf z][hub z][u16 ?]` | the skin file as plain text; empty without one. ? = 1 on Goonstation, 0 on test worlds |
| 0xa8 | `[control z][params z]` | winset; control empty for null, `a;b` passed on as is; a DM list becomes list2params text |
| 0xa9 | `[control z][params z][u32 id]` | winget. winexists: params empty and one more byte `01` |
| 0xb1 | `[template z][clone z]` | winclone |
| 0xb2 | `[window z][u8 show]` | winshow |
| 0xa7 | `[text LF z][control z]` | output(text, "control" or "control:function"); without control it is a 0x27 |
| 0xb4 | `[control z]` | output(null, control) |
| 0xb0 | `[u8 kind][u32 ref](obj, mob: [u16 2 or 1])[u32 datum][control z]` | output(atom, control); kind 1 turf, 2 obj, 3 mob, 4 area; `<< atom` has an empty control |
| 0x84 | `[html z][options z][u8 close]` | browse(); close = 1 for browse(null, ..) |
| 0xfe | `[u32 resource id][name z]` | browse_rsc(); empty name = the file's own |
| 0x79 | `[url z]` | link() |
| 0x62 | `[title z][default z][message z][u32 mask][2 bytes scope][u32 id]` | input(); mask and scope as in 0x11, password = 0x8000, scope `00 40` = a list |
| 0x92 | `[u32 id][message z][title z][u16 n][n x button z]` | alert(); n was always 3, unused ones empty |
| 0x3f | `[u16 n][n x name z]` | answer to c2s 0x64; equal names once, 3000 names came in one frame |
| 0x39 | `[u8 ref type][u32 ref][u32 ?]` | answer to c2s 0x63; type 0 = no such choice. ? was 0 or 4 |

| c2s | layout | meaning |
|---|---|---|
| 0xa9 | `[value z][u32 id]` | winget and winexists reply |
| 0x92 | `[u32 id][button text z]` | alert reply |
| 0x62 | `[one 0x02 argument][u32 id]` | input reply; null is `00 00 ffff0000` |
| 0x64 | `[prefix z][u32 id][u32 mask]` | ask for a list prompt's choices; mask 0 = all types |
| 0x63 | `[name z][u32 id][u32 mask]` | what a choice stands for; send the reference back in 0x62 |
| 0x3c | `[u32 resource id]` | fetch a resource, see below |
| 0x81 | `[query z]` | a `byond://?query` link: runs client/Topic, then Topic() of `src`. Sent still URL-coded; the server decodes href_list. One leading `?` or `#` is dropped; an unknown `src` gives hsrc = null |

- The server checks no reply: a number sent to `input() as text` arrives as a number, a mob too.
- Reference types also seen in 0x39: 5 file, 6 string, 7 turf (packed position, where 0x02 has 3), 0x0a number (f32).
- browse(file), run(), ftp() and output(file) use the 0x9f download with the action
  `##action=browse_file;options=<url-coded>`, `run`, `ftp`, `output_file;window=<control>`. The next one waits for the
  0x9f reply to the one before.
- **0x3c with 4 bytes is a resource id, not a bitmap** (corrects "Per-file 0x3c query" above): with resources
  0..2, `02000000` announced file 2; as a bitmap it would have been file 0. Ids are those of 0xfe. Two files fetched
  this way after the start-up burst, and moving still worked. So "0x3c disables movement" probably comes from the
  bitmap loop asking for an id that does not exist (error `00 0200`); that explanation is not tested.
- **0x9f announcement, byte 21** (before the name): `83` = data obfuscated, `00` = data plain. Seen for .dmi, and for
  .html and .txt. `file("x")` made at runtime first gives a new key in a 0x0e frame.
- One malformed 0xa9 reply (wrong id and length) was answered with a type 0 frame `0200`.

Not proven: replies to file, icon and sound prompts (c2s argument 03); output() of a list (kind 0x0f) and of an
image (it came as 0x26 + 0x33); the two `?` fields; whether the real client may cancel a prompt without `null`.

**What our GTK client does with these (2026-12-30, live-verified against re/chatworld):** `Prompt` -> a dialog
(message, entry prefilled with the default, password masked when `0x8000`), OK sends `Prompt::answer(Some(text))`,
Cancel and window-close send `answer(None)` (null); `Alert` -> a dialog with the DM's own buttons, each sending
`alert_reply(id, button)`. `Winget`/`Winexists` are answered with the empty string automatically — we track no
window state, so "no value" is the only honest answer; DM code comparing winget results will see "". Everything else (skin,
winset, output, browse, link, resource) gets one chat-log line via `ui_summary`.

**List prompts, answered (2026-12-31, live against DD 516.1694 + re/chatworld's
PICKIT/PICKMOB verbs, captured with ss13-client `examples/promptflow`).** The flow the GTK client now runs:
- s2c `0x62` prompt (scope `00 40`) — PICKIT's captured payload (31 B):
  `4c69737400 616c70686100 5069636b206f6e653a00 00000000 0040 00000000`
  = "List", default "alpha", "Pick one:", mask 0, scope `00 40`, id 0.
- c2s `0x64` `choices_request(id, "", 0)` — captured send: `00000000 00000000 00000000` (9 B).
- s2c `0x3f` — captured: `0300 616c70686100 6265746100 67616d6d6100` = alpha, beta, gamma.
  A click on a name answers c2s `0x62` with the NAME AS TEXT (argument 4) — captured send `04 6265746100 00000000`;
  DD logged `PICKLOG pick=beta`. **Proven: the server accepts text for a string list; no lookup needed.**
- c2s `0x63` `choice_lookup` IS answered with 0x39, for texts, objects, numbers and turfs alike (corrected 2026-12-31,
  Claude: 12 lookups on 12 fresh servers, all right in DM too). The earlier "no 0x39 within 8 s" came from promptflow.rs,
  which read frames in two places and threw the reply away. BYOND's client writes the name as on the command line: `\`
  before quotes and backslashes, `-` for a space, and a space at the end; the server also takes it bare.
- **Lists of things work** the same way: `input() in L` gives their names in 0x3f, the lookup gives `[1][object]`, and
  that goes back in 0x62. PICKMOB got no names because `world.mob` is a type, not a list.
- Prompt ids: 0 on a fresh connection; neither 0x3f nor 0x39 carries an id, so the client matches replies
  to requests FIFO (one prompt at a time is exact).

**Skin keys — how a world ships its skin, and `.keydown`/`.keyup` (2026-12-30, by Qwen4).**
A world ships a skin by putting `#include "interface/skin.dmf"` in its `.dme`; DD then sends
the file to every client as the s2c 0xaf frame above (plain text) around world-init. Verified
byte-for-byte: re/keyworld's 0xaf payload is its `.dmf` text + `00` (empty hub) + `00 00`
(the u16, 0 on test worlds) — 188 bytes, embedded in the ss13-client unit tests.
`.keydown`/`.keyup` are NOT built-in verbs: a plain world answers `NoSuchVerb(".keydown")`
(examples/say.rs). Goonstation defines them in `code/modules/interface/input.dm` as
`verb/keydown(key as text)` with `set name = ".keydown"`, `set hidden = 1`, `set instant = 1`
(it upper-cases the key); re/keyworld mimics that and logs `KEYDOWNLOG`/`KEYUPLOG`.
Keys reach the server ONLY as verb commands produced by skin macros: `Any` -> command
`.keydown [[*]]` (`[[*]]` expands to the quoted key name, e.g. `.keydown "W"`), `Any+UP` ->
`.keyup [[*]]`. There are no wire KeyDown/KeyUp events (consistent with the c2s 0x02 note).
Client side: ss13-client captures the 0xaf frame, parses it with byond-skin, and runs
`Keys::press`/`release` on key events; `Effect::ServerVerb` lines go out as c2s 0x02 kind-2
frames. While the command entry has focus, keys are for typing (BYOND's input box swallows
them) — a `typing_in_entry` guard skips macro routing; note GTK4's Entry keeps focus on its
inner GtkText, so `Entry::has_focus()` is false and the guard walks the focus widget's
parent chain. Open: the 0xaf u16 `?` (1 on Goonstation, 0 on test worlds) still unexplained;
key-name case passed through as typed; page/numpad names unmapped.

#### c2s 0x02 movement (2026-12-25; its notes on key events are WRONG, see above)

Movement input is a **0x02 frame** with 10-byte plaintext:

```
[u16 A=0][u16 B=dir][u8 C=0][u32 D=0xffff][u8 N=0]   (all LE)
```

| field | meaning |
|---|---|
| A | sub-frame kind selector; **0 = plain control frame** (libbyond 0x34b6b0 dispatch table at 0x686a44: A∈{0,1}→0x34b710, 2→0x34b900, 3/4/5/7→0x34b770, 6→0x34b880, 8→0x34bc50) |
| B | **BYOND dir bitmask**: N=1 S=2 E=4 W=8 (diagonals 5/6/9/10 presumably; 0 = center/none) |
| C | key-event type: **0 = none** (the C-switch at 0x3422f0 via table 0x6866d4 returns a null event for C=0; C∈1..10 select DM KeyDown/KeyUp/etc. — still un-decoded) |
| D | key value when C≠0; **0xffff = no key** |
| N | count of trailing submessages; **0 for movement** |

Verified live (dmdiff, coordinate MOVELOG in `mob/Move` override): arrow-key
injection into the real wine client produced exactly one 0x02 per press, and
the decoded plaintext B field matched the server-side `dir` argument 1:1
(`00 00 01 00 00 ff ff 00 00 00`=N → MOVELOG dir=1 (3,3)→(3,4); B=2→S;
B=4→E; B=8→W). Movement bypasses the DM event system entirely —
`KeyDown`/`Movement` client overrides never fire for arrow movement; the
frame goes straight to `mob/Move(new_loc, dir=B)`.

**Movement gating (why our probes were ignored — critical):**

DD **silently drops 0x02 frames** unless the connection completed the exact
official post-ready handshake **with no outstanding RSC fetch**:
- Required sequence after 0xb7 READY: `0x0b [00000000]`, `0x0d [7f 00]`,
  `0x19 []`, `0x0b [01000000 02000000]` (the `[1,2]` list — earlier
  captures showing 4/12-entry `[1..N]` lists also worked, but the 12-entry
  one did NOT enable movement; the captured `[1,2]` is the safe choice).
- A **0x3c RSC fetch outstanding before the handshake blocks movement**
  (isolation-verified: same frames with RSC fetch → no MOVELOG; without →
  MOVELOG). On real SS13 servers the client presumably finishes resource
  load/ack before enabling input.
- Rapid reconnect hammering makes movement intermittently fail even with
  correct frames (per-IP throttle — libbyond 0x40a0c0 token bucket, budget
  conn[0x264] clamped ≤1499, refilled per tick). Space connections out.

Driver API: `GameSession::send_move(dir)` + `postlogin::move_input(d)` +
`postlogin::dir` constants + `info_request_list`. End-to-end verified by
`examples/move_test.rs`: send_move(NORTH) → MOVELOG + s2c echo = 0x07 datum
frame for the mob ref with `dir=1, dir_explicit=true` + 0x07 delta frame.

**RSC-fetch interaction (2026-12-25, same session):** a **4-byte bitmap
0x3c query** (even "missing everything") puts DD in a state that drops 0x02
movement for the REST of the connection — including a second handshake
afterwards (`rscagain` variant) and regardless of order (`hthenr`:
handshake→fetch→move fails; `exactrsc`: fetch→handshake→move fails). The
**empty-payload 0x3c** (official style, `postlogin::rsc_fetch()`) is
INERT on a resource-less world (no reply) and movement stays enabled
(`rscempty` variant delta=+1). `fetch_rsc_files` now sends the empty query
first and only engages the bitmap loop if DD announces files; movement
interaction on a *resource* world still unverified. GTK live viewer wired
for arrow-key movement (`ss13-client --live PORT`: arrows = move, WASD =
pan, +- = zoom).

**Update 2026-12-27 (resource world):** the empty query is NOT inert there: it
returns a 0-byte `resources` stub. The client now sends the bitmap query only
on a throwaway connection (`download_rsc`) and no 0x3c on the gameplay one.
Arrow keys verified in the GTK window under Xvfb.

**0x02 parser internals** (server-side libbyond 0x34bfd0, read order):
u16 A → u16-or-u32 B (global flag byte 0x7fe4d0: set → u32) → u8 C →
u32 D → `3422f0(&out, conn_idx, C, D)` builds the key event (null for C=0)
→ u8 N → N submessages, each `u8 subop` (table 0x686a80):
- subop 0 → {u8 C, u32 D} → 3422f0 (secondary key event)
- subop 1 → {u32} → 4b92f0
- subop 2 → NUL-string → 4b9270(..,6)
- subop 3 → {u16 key, u16/u32 keycode-idx, str} → static keycode-table
  lookup (0x7f8f84/0x7f8f88) → 3cc570 (0xffff → error path 3cc6a0) —
  **the DM KeyDown path** (keycode table still un-decoded)
- subop 4 → NUL-string → 4b9270(..,6)

Note 0x34b6b0 also gates on **conn[0x5c]** (0/0x22 → silent skip,
0x2a → 0x34bac0, 6 → 0x34b868) — that byte is the "input enabled" state
flag, consistent with the gating above.

**S→C framing reminder (re-confirmed):** `[u16 type BE][u16 len BE][enc]`
— **no seq field** (seq is TX-only). Hello both ways: `[0001][0016][22B
plaintext]`.

#### s2c 0x07 viewer-mob MOVE echo — DECODED by differential capture (2026-12-30)

After a **successful** c2s 0x02 move, DD sends an s2c **0x07** frame that is
**neither** the 0xe7 AtomList **nor** the `[u16 1]` AtomDelta — the client left it `Unknown`. This is the frame the live view
needed to move our own mob. Reproduced on a density=0, timer-free copy of dmdiff (6×6 and 12×12), MOVELOG in the
DD stdout log (DD runs **ultrasafe / no file access**, so `world.log` is never created — world output mirrors to stdout).

Three observed shapes, all proven against MOVELOG lines:

| len | when | carries |
|-----|------|---------|
| **77** | move where **dir changed** | position + dir + seq/ref tail |
| **60** | move where **dir unchanged** (e.g. two N in a row) | position only; truncated after `ff ff` (off48-49), **no** dir/ref |
| **29** | **blocked** move (mob did not move) | distinct shape; starts `[u16 1]` so it currently mis-parses as an **empty AtomDelta** |

**77-byte layout (offsets proven by capture):**

```
00 01 02 03 04 05 06 07 08 .............. 15
16 .............. 21 22 23 24 25 26 27 ... 31
32 .............. 39 40 .............. 47
48 49 50 .............. 58 59 60 .............. 66 67 .............. 76
```

- **off 23/25 = dest_x−1, dest_y−1** (display coords, u16 LE each: `u16@23`,
  `u16@25`). **PROVEN** across N/E/W/S, 6×6 **and** 12×12 (no y-flip in this frame — the
  MAPHEIGHT−y flip is a 0x07 *AtomList-record* property, not this one), and repeated moves.
- **off 35/37 = duplicate of off 23/25** (exactly 12 bytes apart; same values). **PROVEN.** Use as a consistency check.
- **off 59 = dir** (BYOND bitmask N=1/E=4/S=2/W=8) — present in the **77-byte** form only. **PROVEN** (N=1, E=4, W=8, S=2).
- **off 67 = u32 sequence/ref counter** — session-dependent start value, increments per move frame; correlates with the
  0x26 datum-frame ref. Meaning only partially understood (not needed to relocate the mob).
- **off 4..7 = `00 01 30 06`** constant across all captures and both map sizes (candidate signature; `30 06` meaning unknown).
- **off 22 = `0x42`** constant (candidate marker). **off 48/49 = `ff ff`** (present in 60- and 77-byte forms).

**60-byte form:** identical to the 77-byte form up to off 49, then truncated — position still at off 23/25/35/37, but **no** dir
(off 59 reads 0) and no ref. Observed when consecutive moves keep the same dir.

**29-byte blocked frame** (verbatim, blocked E into a dense mob at (4,4)):
```
01 00 00 00 01 00 00 00 00 01 00 04 01 00 00 00
00 01 00 0b 00 00 00 00 00 00 00 00 00
```
off 11 = dir (04), off 19 = seq/ref (0b). No position (mob stayed put). Full structure unknown.

**Robustness:** a no-mob world produced a frame **byte-for-byte identical** to the with-mobs N frame except off 67 (ref 08 vs 0a).
So the frame structure does **not** depend on other atoms/mobs in view — only the sequence counter differs.

**Still unknown / not proven (do NOT guess in code):**
- **off 0/1** (2 variable bytes). Fits "(03=horizontal E/W, 05=vertical N/S, then the destination coordinate along the move axis, −1)"
  across all 7 move captures, but **no diagonal samples** and not independently confirmed. Not needed for position (off 23/25 suffice).
- **off 3** varies with map size (`03` on 6×6, `06` on 12×12) — maybe map_dim/2; unproven.
- **off 6/7 (`30 06`)** constant everywhere; meaning unknown.
- **60 vs 77 trigger**: correlated with "dir unchanged" vs "dir changed" on limited samples; exact server rule unproven.
- **29-byte blocked frame**: full grammar unknown (only dir/ref offsets noted).

Verbatim captures used for the unit tests are embedded in `byond-protocol` (`atomlist.rs` tests): 77B N/E/W/S, 60B
same-dir, 29B blocked, and the 12×12 variant.

**Implementation (2026-12-30):** `ViewerMove::parse` (atomlist.rs) gates on len ≥ 39 + `off22 == 0x42` + duplicate-position consistency; driver.rs yields `Event::ViewerMove` in the 0x07 chain (after AtomList, before AtomDelta). ss13-client identifies the player datum as the Mob-family datum no AtomList entry references, seeds a synthetic render atom (nn 0x9000) from the AtomList viewer header and relocates it on ViewerMove. Live-verified vs MOVELOG: `(3,3,1) -> (3,4,1)` → model atom at display (2,3).

#### Offline capture-decode recipe (2026-12-25) — GF(2) key solve

Relay captures (relay.py) can't be decoded via key0 when the handshake
response spin gives garbage; solve the **final key directly** instead:
1. Split at hello frames (`00 01 00 16` + 22B) — one solve per session.
2. The 47B guest login plaintext is known: `[0,0,0x7e]+NATIVE_BLOB_A+
   nonce+ NATIVE_BLOB_B + 5 zeros` (nonce is client-random — irrelevant if
   you solve per-bit against the *observed* wire bytes and only need the
   constant parts; the solve works because key bits are recovered from
   `wire_i = (key >> c_i) & 0xff + c_prev + p_i` equations, c = running
   plaintext-byte-sum).
3. GF(2) Gaussian elimination on the first 47 bytes → full 32-bit key.
   (An "inconsistent" flag from the eliminator is a red herring — verify
   by decrypting ALL frames and checking checksums.)
4. Then `[seq][type][len][enc]` per C→S frame; `[type][len][enc]` per S→C.

#### Wine capture stack (what actually works, 2026-12-25)

- Xephyr `:99 -screen 1280x800 -ac` + openbox, **start each with `setsid
  nohup`** or the Bash tool kills them at command exit.
- dreamseeker with `WINEDLLOVERRIDES="d3d9=builtin"` (software D3D9; DXVK
  swapchain crash-loops). Connect via `byond://127.0.0.1:<relay-port>`.
- Key injection: **XTEST only** (`xdotool key Up` after
  `xdotool windowactivate --sync <mapped-window-id>`). XSendEvent
  (`xdotool key --window`) never reaches the game. Wine's `+keyboard`
  trace confirms delivery.
- Default keymap: **only arrow keys generate 0x02 movement frames**; letter
  keys produce nothing (no custom keybindings in a fresh profile).
- Find the game window: iterate `xdotool search --name diff`, pick the one
  with `Map State: IsViewable` (splash screens are unmapped).

#### STATIC .dmm MAPS ARE NOT STREAMED TO CLIENTS (verified 2026-12-24)

For a world whose turfs come from a compiled **.dmm static map**, DD 516
streams **no turf atoms at all** — not to our client, not to the official
Windows 516 client (screenshot of dreamseeker under wine shows a BLACK map
with only runtime-spawned atoms rendered; `re/ds_win.png`). Server-side the
view is fine: a `view(5, mob)` DM probe (`VIEWPROBE` in diff.dm, logged to
world.log) counts all 51 atoms. The 0x08 burst carries ONLY atoms created
at runtime (the 12 dmdiff objs); 0x07 carries viewer + dmm-placed mobs
only. Static-map turfs/areas surface solely as their **type-prototype datum
frames** (e.g. the single "turf" / "area" 0x26 frames).

**Implication for the SS13 client: none — this is the right architecture.**
Goonstation generates its maps at RUNTIME (custom map loader `new`s every
turf), so every turf/mob/obj arrives as an atom-creation stream — exactly
the 0x26 datum + 0x08 burst path our client implements. Per the standing
directive ("our own implementations need 100% SS13 game accuracy, not BYOND
internals"), static-.dmm streaming is a non-goal; do not spend more RE
budget on it.

#### Differential test-world recipe
Baseline world lives at **`~/ss13re/re/dmdiff/`** (persistent — the earlier
`/tmp/dmdiff` + `/tmp/dmw_*` variants were wiped by /tmp cleanup; sources are
recreatable from this section). 12 runtime objs each with one distinctive
builtin (base/istate(marker1)/dird(dir=4)/alpha(128)/color(#ff0000)/
pixel(10,-5)/layer(5.5)/plane(3)/dense(1)/glide(8)/desc/opaque) + mob
"mobvar"(icon_state=marker1) + turf "tname"(density=0), all spawned from
`mob/Login()` (timing pitfall below). Capture tool is now in-repo:

```sh
cd ~/ss13re/re/dmdiff
WINEDEBUG=-all wine "~/.wine/drive_c/Program Files (x86)/BYOND/bin/dm.exe" diff.dme
LD_LIBRARY_PATH=~/ss13re/byond-linux/byond/bin ~/ss13re/byond-linux/byond/bin/DreamDaemon diff.dmb 52100 &
cd ~/ss13re/client && cargo run -p byond-protocol --example capdump -- 52100 /tmp/cap.txt 5
```

`capdump` (client/crates/byond-protocol/examples/capdump.rs) does native
login → bundle rsc → ready → drains frames, writing `TYPE hexbytes` lines.
For single-attribute variants, copy the world, tweak one line of diff.dm,
recompile — each field re-derives in minutes.

#### DreamDaemon timing pitfall
- `spawn(N)` inside `world/New()` fires at world-time N, which can elapse
  BEFORE a client finishes logging in (observed: spawn(4/8/12) fired at
  worldtime 4/8/12; login completed at worldtime 18 — client got nothing).
  Schedule gameplay spawns from `mob/Login()` instead. Roughly N/8 ≈ seconds.

#### Test-world toolchain (live)
- Linux `DreamMaker` and wine `dreammaker.exe` are NO-OP STUBS (identical dmb
  regardless of source). The real compiler is wine **`dm.exe`** —
  `~/ss13re/byond-win/byond/bin/dm.exe` reports "DM compiler version
  516.1694" (matching the server) and works under a fresh wine prefix
  (`wineboot --init`, wine 11.22, no X needed for compile); the older note
  referenced a `~/.wine` install of 514.1589. The .dme MUST use
  `#include "file.dm"` lines (CRLF). dmm coordinate minimum is 1.
  Compile: `wine ~/ss13re/byond-win/byond/bin/dm.exe test.dme`.
- DD run: `LD_LIBRARY_PATH=~/ss13re/byond-linux/byond/bin DreamDaemon
  test.dmb PORT`. DD console BUG lines ("Sequence number ...", "Network
  message underflow") are the RE oracle.

### Datum serialization (map/atom stream)
- `Byond_WriteVar`, `Byond_WriteVarByStrId`, `Byond_WritePointer`,
  `Byond_WriteList`, `Byond_WriteListIndex` — tag-byte value serialization
  (tags observed < 0x56, incl. 0x2a, 0x0=null-ish). This is the SS13 atom-state
  wire format.
- Icon pipeline: `MapIconList`, `GetCidIconList`, `SendMapsThreads`,
  "BYOND Error: failed to add new icon cache entry", "BUG: Corrupted BYOND 3.0
  .dmi file" — icons stream as DMI chunks with a cache.
- `DungClient::ParseUserCommand`, `ExpandCommand`, `FullExpandCommand`.

### Client state machine (byondcore.dll FUN_1001a540)
- Switch on connection-state global: case 0 → pre-login command handling;
  case 1 → FUN_1001b510; case 2 → password flow ("Incorrect password for key");
  case 3/10/13 → history (`!` prefix history recall, re-send via FUN_10291920).

## What's unknown / next steps
1. ~~**Login message**~~ SOLVED: type 0x1a, see login section.
2. The state that unlocks 0xa0/0xa1/0xe4 handlers (login established?).
3. ~~**0x26 datum grammar**~~ SOLVED via differential test worlds (see
   "0x26 datum streams — FULLY DECODED"): name, icon file id, icon_state,
   family char, icon size, dir, density flag, layer f32, tagged extras
   (color/alpha 0x40, glide 0x10, plane 0x80). No libbyond decompilation
   needed — captured streams + one-var-per-world diffs are enough.
4. ~~Map stream layout~~ SOLVED: 0x26 instance streams (above) + 0x08 atom
   render-state sections (positions/dir/datum-refs/pixel offsets, decoded).
   ~~rsc/data 0x9f download path~~ SOLVED incl. per-file missing-resource
   bitmap query. Remaining: 0x07 record semantics (invariant to atom icons/
   states in tests; likely icon-cache metadata), 0x61/0x20/0x3e/0x6a
   semantics, and the icon_size u16 pair being unverified at non-32px.
   ~~atom-delete frames~~ SOLVED 2026-12-25. ~~overlay compositing~~
   SOLVED 2026-12-25 (overlay list in 0x26 + /image datum frames + client
   render; s2 middle field still unknown-semantics but not needed).
   ~~runtime var-update frames~~ SOLVED 2026-12-25 (grammar + client
   rebind/dir/pixel application; see "runtime VAR-UPDATE frames" bullet).
   ~~runtime MOVE frames~~ SOLVED 2026-12-25 (obj record `idx` = `nn`, mob
   record `idx` = AtomList enumeration idx; both applied to LiveModel; see
   "Move frame" bullet). Open sub-question: occupied-target 44B frame extra
   bytes (partial occupant (handle, nn) findings, layout varies — deferred,
   not needed for rendering).
   Deprioritized per project directive: blobA/blobB synthesis, 0x6b2d
   container checksum.
5. ~~success-response prefix meaning~~ SOLVED: it was ciphertext; layout is
   `[ver][490][3B][spinA][X][spinB]` (see Key agreement).
6. ~~client→server ciphering~~ SOLVED: all post-handshake payloads both ways,
   with len including the checksum byte.
7. Why a second verified type-0 frame (seq=1) got no reply — likely needs
   Login first. Also: exact nature of clock helper 0x4c2ff0 (unresolved PLT).
8. ~~**Movement input**~~ SOLVED 2026-12-25: c2s 0x02 grammar + gating
   (see "c2s 0x02 INPUT GRAMMAR"). Driver `send_move` verified end-to-end.
   Key events: SOLVED 2026-12-30, they are verbs (see "c2s 0x02 command frame").
   Open: mouse kinds 5-8 live, turf refs (type 3), file arguments (03),
   prompts (`input()`), key-hold repeat, conn[0x5c] on a real SS13 server.
9b. ~~**An address to connect to**~~ DONE 2027-01-01: `--play [HOST:]PORT` (play.rs `Target`).
   No wire change: the protocol carries no hostname anywhere — login (0x1a) and hello are
   address-independent, so connecting to a remote server is purely a client-side resolve + TCP.
   Names resolve to ALL addresses and each is tried (live finding: `localhost` returns `::1`
   first while DD listens IPv4 only; a single-address connect hung). Unresolvable name: one
   clear error, exit 1, no retry. Proof: `re/walkworld/address_check.sh` EXIT=0.
9c. ~~**A server that restarts**~~ DONE 2027-01-01: `world.Reboot()` draws s2c 0x1e
   (EMPTY payload) and leaves the TCP session OPEN — no FIN, no 0x00 — so the client
   acts on the frame and rejoins with a fresh connect+login to the same port (see
   "World restart: s2c 0x1e" below). Live-proofed: `re/rebootworld/reboot_check.sh`
   EXIT=0 (banner up, REBOOTLOGIN=2, map pixel-identical after the rejoin).
9. ~~**Ping display**~~ DONE 2027-01-01: the ping is NOT c2s 0x0d (which DD never
   answers — "Ping (c2s 0x0d)" below stands) but the **liveness probe**: c2s 0x8f
   `[tag u16][value u32]`, answered by s2c 0x90 with the SAME body verbatim (fugue
   proto/msg.h names; captured and proved below, "Ping: the liveness probe"). The
   status bar of ss13-client's play.rs shows the measured round trip ("Ping: NN ms",
   an em dash until one is measured); live-proofed by `re/statusworld/ping_check.sh`.
   The REST of that step (pager/tab/map-stats frames) is still unidentified — RE, Claude.

## RE recipes (what works on this box)
```sh
# Ghidra headless (12.1.4; rea wants >=12.2 but raw Ghidra works):
/opt/ghidra/support/analyzeHeadless ~/ss13re/re libbyond -process libbyond.so \
  -noanalysis -postScript /path/Script.java -scriptPath /path
# Java scripts: extend ghidra.app.script.GhidraScript; DecompInterface for C.
# NOTE: no PyGhidra; use Java. Project dir can't start with '.'.
# Symbols: objdump -T libbyond.so | c++filt  (480 Dung exports)
# byondcore.dll: objdump -x ... | export names (2836), strings via Ghidra DumpStrings.java
# Server oracle: run test world, probe, watch dd.log + RST behavior.
```

### Appearances: s2c 0x26 — SOLVED 2026-12-30, replaces the older 0x26 notes

The full layout is at the top of `byond-protocol/src/datum.rs`. Found by changing one DM variable at a time; all 195
frames of a Goonstation login parse. What the older notes got wrong:
- The "family" letter is the `text` variable (`o`, `m`, ... are only its defaults), the "icon size" is maptext_width
  and _height. Do not tell mobs from objects by it: 0x07 has mobs, 0x08 objects, 0x38 names the client's own datum.
- What follows the layer is `screen_loc`, then a bit mask with one field per bit; images are not special.
- Icon numbers are resource numbers, see below.

### Resource files by number: c2s 0x3c — SOLVED 2026-12-30

`0x3c [u32 number]` asks for ONE file: the number in 0x26, 0xfe and so on. It is not a "have" bitmap. The server
announces it (0x9f), we accept (0x9f), it sends the data; or 0x00 `0200` if there is no such file. One at a time.
Most files come inside a one-entry .rsc container; its key field is hidden under the fixed seed `45dd0ba6` with the
usual cipher, and the data under that key (`rsc::unwrap_entry`). Movement still works afterwards (`tests/live_ui.rs`).

### Frames over 64 KB

`[00a0][0006][u16be type][u32be length]`, then the encrypted message as usual (`handshake::take_frame`).

### Areas: s2c 0x20

Follows each 0x61 or 0x14 and covers the same tiles with the same run packing: `[area indexes][u16 n]` and
n x `[u32 area index][u32 datum]` for areas not seen before (`grid.rs`). Goonstation lights rooms through area overlays.

### More of the view frames — 2026-12-30, from a real Goonstation round

- 0xf1 is `[u16 n]`, n positions, then n turfs and n areas, both run-packed like 0x61 (`grid.rs`).
- 0x07/0x08 section 6: 4 x i16 (0,0,4,4 seen). Section 9: particles, skipped. Header bits 40 and 80 of 0x07 have a
  varying length; the parser takes the one at which the rest fits (`view.rs`).
- 0x26 bits: mouse_opacity is `bits >> 12 & 3`: 0 = 1, 1 = 2, 3 = 0. (Bit 4, noted earlier, is not it.)
  animate_movement is c000. Flag 01 has one byte, unknown.
- 0x9f data: `[key][ffffffff][u32 piece, from 1][u32 pieces + 1][u32 offset]`; pieces are just under 512 KB.
- `DDMI` files are icons described by steps (/icon procs); see `byond-icons/src/recipe.rs`.
- Drawing: a missing icon_state falls back to the unnamed state, else nothing is drawn. Planes and appearances whose
  render_target starts with `*` are not drawn themselves.


### Images and animations: s2c 0x33, 0x34, 0x35, 0xd8, 0xf0 — SOLVED 2026-12-30

Layouts at the top of `byond-protocol/src/effects.rs`: 33 image comes, 35 image changed, 34 image gone, d8 vis_contents
of holders outside the view records, f0 `animate()`. Found by one change at a time and checked on three recorded
Goonstation rounds: every one of these frames parses. Traps:
- The kind numbers differ: an image is on 1 object, 2 mob, 7 turf; vis_contents and f0 use 1 turf, 2 object, 3 mob.
- In f0 a step that continues another ends in two bytes of left-over memory, not a zero.
- `from` and `to` of a step carry the atom's own pixel offsets; the atom's record already has the final ones.
- A 0x20 can come on its own, without tiles: a new look for known areas.
Not proven: the u32 in a turf's d8 record, flag 8000 of a step, client animations (kind 5) beyond the layout.

### Speech bubbles

Not a frame of their own: the speaker's vis_contents hold a manager object, its vis_contents a holder object, and on that is
an image with only `maptext`, faded in by f0. The text styles are the map's `style` in Goonstation's skin.dmf.

## Gliding (proven on a test world and in live Goonstation, 2026-12-30)

- 0x37 = two u32: server tick, client tick, in milliseconds (`1900000010000000` = 25 ms, 16 ms after `client.fps = 60`).
- The server sends no glides: 0x08/0x07 only give the new tile. The client works the glide out itself.
- 0x26 datum: flag 0x10 = `glide_size` (f32, pixels per server tick; absent or 0 = automatic, at least 4).
  `animate_movement` is in the bits c000: 0 = FORWARD (1), 4000 = SYNC (3), 8000 = SLIDE (2), c000 = NO_STEPS (0).
- `client.glide_size` comes as a 0x38 with a datum of its own; not used by our client yet.
- Client: `glide.rs`. The camera takes the glide of whoever moves the way of the eye. The automatic speed
  above 4 pixels per tick is our own estimate, not compared with the real BYOND client.

## Sound: s2c 0x6d and 0xfd, c2s 0xfd (2026-12-30, Pingle)

Layouts at the top of `byond-protocol/src/sound.rs`. Found by changing one var of a `/sound` at a time (about 90 frames);
one recorded Goonstation round (lobby, start, 7 minutes, walking, talking): 39 sound frames, all read to the last byte.
- 0x6d plays, changes and stops. `sound(null)` has file ffff; with channel 0 it stops everything. No name, only the file's
  number: fetch it with c2s 0x3c.
- The channel's low byte is only right up to 127; above, the real one is a u16 of its own (flag 10).
- Volume is a u16 (100 = 00ff; the server sends no more than that, whatever DM code sets), pan a byte around 80 in a u16. `<< 'a.ogg'` without `sound()` has pan ffff: middle.
- `falloff` alone is not sent, only with x, y, z. Lists of `environment` and `echo` come whole, defaults filled in.
- 0xfd `[u32 query]` is `client.SoundQuery()`. DM code sleeps until c2s 0xfd answers, and Goonstation asks (volume sliders,
  music). Layout proven by the server printing back what we sent, each field with a value of its own;
  no query came in the recorded round.
- `load_resource(file, time)` is 0x00ff `[u32 file][i32 seconds, -1 = for ever]`. Seen once, not used by our client.
Not proven: the last byte of an answer's entry (no visible effect), the u16 after an atom's
ref (looks like the id in 0xf0), several files in one load_resource, sounds in a Goonstation round beyond that one recording
(flags 20, 40, 80 were seen on test worlds only).

**Second-world confirmation + new bytes (2026-12-31, `re/soundworld`, DD 516.1694, port 52199 in the
test; captures with `examples/sounddiff.rs`).** One world, one 0.4 s 440 Hz `beep.wav`, one var changed
at a time. The 9-byte frames read as `[u16 file][u16 ??][u8 repeat][u8 channel][u8 ??][u8 volume][u8 0]`
(the two `??` stayed 0 in every capture — maybe wait/offset, unproven):

- Default play: `01 00 00 00 00 00 00 ff 00` (file 1, vol 100). Same bytes at every login and every BEEP.
- Volume byte: 0 -> `00`, 25 -> `40`, 50 -> `7f`, 100 -> `ff`. Not exactly v*255/100 (50*2.55 = 127.5 went
  DOWN to 7f, 25*2.55 = 63.75 went UP to 40) — some curve or table, unproven.
- Channel byte: 5 -> `05`, 0 -> `00`. `channel=200` (12 B): `01 00 00 00 00 49 ff 00 10 c8 00` —
  the channel byte is `49` = 200-127 (so values >= 128 carry a flag), then flag byte `10` and the real u16 `c8 00` = 200 LE
  after the trailing 0. Confirms the "low byte only right up to 127, flag 10 carries a u16" note above.
- Repeat byte: 2 -> `02`, 0 -> `00`. Nothing else changes.
- `sound(null)` stop: `ff ff 00 00 00 00 00 ff 00` — file ffff, rest identical to a play frame.
- **NEW: a runtime error inside the sound verb produces a stop frame.** `src << sound('beep.wav', x = 1)`
  ("runtime error: bad arg name 'x'") sent exactly one `ffff...` stop frame; reproduced in a clean session
  (BEEP, BEEPERR, BEEP -> play/stop/play frames, one per verb). Whether that is "the expression evaluated to
  null" or "errors flush scheduled output" is unproven; a client should just treat 0x6d ffff as "stop".
- Positioned sound (`var/sound/S = sound('beep.wav'); S.x = 20; S.y = 0; S.z = 0; src << S`, 26 B):
  `01 00 00 00 00 00 00 ff 00 02 00 00 a0 41 00 00 00 00 00 00 00 00 00 00 80 3f`.
  After the 9-B header: `02` section tag, `00 00`, `00 00 a0 41` = 20.0 f32 LE (x; x = -20 gave `00 00 a0 c1`),
  then nine 00 bytes and `80 3f`. Consistent with y/z f32 zeros plus a 1.0 f32 falloff (matching "falloff alone is not sent,
  only with x, y, z"), but the exact byte split is NOT proven here.
- `src << 'beep.wav'` (raw file, no sound(), 19 B): `01 00 00 00 00 00 00 ff 00 01 ff ff 00 00 00 00 00 00 ff`
  — the 9-B header plus an extra section whose `ffff` is the pan-middle marker from the note above.
- The file number (0001) is the resource number in the .rsc; the client fetches it with c2s 0x3c before playing
  (as the section says). The fetch path for sound files was not re-verified here (rsc.rs unchanged; covered by live_native).

## Mouse: every event (proven against a logging world, 2026-12-31)

c2s 0x02 command frames. Kinds 3 click, 4 double click, 5 up, 6 down, 8 entered/move: source = the atom, arguments
location, control, params. **Kind 7 is an event on the client**: `id` = the event, source Null, the atom is argument 1:

| id | proc | arguments |
|---|---|---|
| 09 / 0a / 90 / 91 / f3 | Click / DblClick / MouseUp / MouseDown / MouseMove | object, location, control, params |
| 92 / 93 | MouseDrop / MouseDrag | object, over, src location, over location, src control, over control, params |
| 10a | MouseWheel | object, dx, dy, location, control, params |

- The server accepts no other ids for kind 7 (server 0x34b880) and ignores them silently.
- Argument tags above 4 are read as null and do no harm. Null as a reference works everywhere.
- After a MouseDrop the server calls MouseEntered for `over` by itself.
- The atom's own MouseDrop runs from the client proc's `..()`.
- Several test connections at once from one computer are one guest: only one survives. Test one at a time.

## Ping (c2s 0x0d): DD does not answer (2026-12-31)

The real client's ping frame is c2s 0x0d, payload `7f 00` (capture; `postlogin::ping`). Sent
against DD 516.1694 (testworld :52311-52313 and re/statusworld) after world-init, 6 pings per run at 1.5 s spacing, in six payload
shapes — `7f 00`, empty, `u16 n`, `u32 n`, `u64 n`, `7f00`+`u32 n` (LE counters):

- **No reply frame of any kind** — not 0x0d, not anything else. The session stays open (`closed=false`) and all
  other traffic keeps working.
- DD sometimes prints `BUG: Network message underflow (13,0)` and `BUG: Network message underflow (60,5)` during ping
  runs (raw logs: re/statusworld/ping_dd_5231{1,2,3}.log): 1+0, 6+7 and 6+5 lines over three runs. The counts do
  NOT track the pings sent (pingprobe's 11 pings → one (60,5) line; pingvar's 30 pings over 5 runs → 6 (13,0) + 5
    (60,5)), and ping-free runs (the verbs example :52318, a --play run :52317) print nothing. 13 = 0x0d and 60 =
    0x3c are suggestive, not proven; an earlier round saw (60,5) once during an rsc-fetch race. Recorded, not guessed.

So a ping display cannot be built on a 0x0d echo with this server, and 0x37 is a one-time tick setting (one frame per
connection in a quiet world), not a latency source. ~~How the real BYOND client measures ping is open~~
**Found 2027-01-01: it is the liveness probe, c2s/s2c 0x8f/0x90 — see "Ping: the liveness probe" below.**
Repro tools: `examples/pingprobe.rs` (sends timed pings, logs every frame back) and `examples/pingvar.rs PORT VARIANT`
(one payload shape per run). **Superseded 2027-01-01: the ping is the liveness probe
below, not this frame — 0x0d stays unanswered, and it is not the ping.**

## Ping: the liveness probe, c2s 0x8f / s2c 0x90 (2027-01-01)

The ping frames, named by fugue's `proto/msg.h` (Unlicense): `Probe = 0x008f` in BOTH
directions — "a liveness probe: answered with ProbeEcho carrying the same body" — and
`ProbeEcho = 0x0090`. Layout of the body (fugue `dec_s2c_0090_probe_echo.cpp`): EMPTY,
or `[tag u16 LE][value u32 LE]` — "the server's echo of a C2S::Probe, the probe's
body verbatim".

**Captured and proved against DD 516.1694** (re/statusworld, `byond-protocol --example
probeping PORT SECS SHAPE`, ports 52331/52332/52344; evidence
`re/statusworld/evidence_2027-01-01_ping/probeping_tagged_52344.txt`):

- c2s 0x8f `[tag u16][value u32]` → s2c 0x90 with the SAME six bytes, verbatim, one
  per probe. Tag 1 / value 0x11223345 came back as exactly `01 00 45 33 22 11`;
  tags 2..6 likewise. 6/6 in every run.
- **RTT** (send instant → echo): 59.7–65.8 ms tagged (median 61.8–62.2) on
  port 52331, 59.8–63.9 (median 61.8) on 52344. These are the tool's loopback numbers; the
  `--play` client measured 4–102 ms in its own runs (below) — same mechanism, different process timing.
- c2s 0x8f EMPTY → s2c 0x90 EMPTY (`RECV type=0090 len=0 payload=[]`, 6/6) — matches
  fugue's "Empty for DreamDaemon's own idle probe".
- **DD's log stays clean**: no `BUG: Network message underflow` lines (the 0x0d runs
  printed them; see above). Session stays open; all other traffic unaffected.
- **The server's own 0x8f was NOT observed** in 12 s idle runs (probing's summary:
  `s2c 0x8f server probes seen: 0`). Echoing one back as c2s 0x90 with the same body is
  implemented in play.rs from the documents (fugue + the "Names for frames we skip"
  list below), **not observed live** — do not claim it proved.

**Implementation** (2027-01-01, ss13-client's play.rs — no byond-protocol change: the
frames ride through as `Event::Unknown`, and `probe_frames_reach_the_loop_as_unknown`
proves no parser claims them): a `Pinger` sends one tagged probe every 3 s while the
session is up (not down, not kicked), keeps the pending tags with their send instants
(bounded at 8, forgotten after 10 s so a recycled tag can never match an old send), and
turns a matching 6-byte echo into a round trip. The status bar shows "Ping: NN ms" — the
last measured round trip — or "Ping: —" until one is measured; a reconnect replaces the
Pinger (a new session measures its own ping). The s2c 0x90 echo is consumed: the same
tag twice is one round trip, not two. An echo that is not the captured six bytes (an
empty-probe echo, a short body) is ignored — never guessed.

**Live proof**: `sh re/statusworld/ping_check.sh PORT DISPLAY` EXIT=0, run twice with
identical structure (ports 52342/52343, Xvfb :85/:86): the client log carries ≥3
`status: Ping: NN ms` lines with plausible, ever-changing values (run2: 9, 8, 6, 4, 102,
100 …; run3 likewise); the bar's pixels carry a THIRD text group the pre-ping bar did not
have (clusters shot1/shot2: `[(11,57),(78,146),(168,232)]` vs the reference
`re/statusworld/status_shot2_20261231.png` `[(11,57),(79,147)]`, zero text px where Ping
is drawn), ~119 text px in the ping region, and 20–92 px change between the two shots
(the value updating live). DD's log clean (no BUG lines). Evidence:
`re/statusworld/evidence_2027-01-01_ping/` (shots, client/DD logs, both check outputs,
the probeping capture).

## Files, pictures, pages: traps (2026-12-31)

- Ask for resource files ONE at a time. Several requests at once and the server mixes them up (7 of 30 arrived).
- A file that already came CAN be asked for again: ask for it a second time, after the first came (sequentially),
  and it is sent again — walkworld blank.dmi, id 0x0, 458 bytes, arrived twice; DD 516.1694, 2026-12-31,
  `byond-protocol --example refetch` (REFETCH-YES). The one-at-a-time rule above is about concurrent asks, not
  re-asks: a sheet the client threw out of memory can be fetched back.
- DMI frames lie all directions of frame 1, then all of frame 2: `first + frame * dirs + dir`.
- WebKitGTK without a desktop setting for the font resolution blows pages up 1,099 times: set `gtk-xft-dpi`.

## flick(), transforms, icons made at run time (2026-12-31, Claude)

- **0x6c flick()**: `[u8 0][state NUL][u8 kind][u32 ref][u32 the atom's own icon, ffff none]`, or `[u8 1][u32 file][u8 kind][u32 ref]`
  for a whole file; then `[u16 atom id]` unless it is a turf. Kind 0 mob, 1 turf, 2 object. No length is sent: the client plays the state once.
- **Transforms** are six floats of the appearance (a b c d e f of matrix()), about the middle of the icon; overlays and vis_contents turn along
  (RESET_TRANSFORM = appearance flag 8). animate() between two rotations turns, it does not shrink on the way.
- **Direction order in icons**: south, north, east, west, southeast, southwest, northeast, northwest.
- **DDMI recipes** (icons made with /icon procs): every step known is in `byond-icons/src/recipe.rs`, compared with the server's GetPixel in
  `tests/recipes.rs`. An unknown step makes the thing INVISIBLE; it is logged as `icon N: unknown step`. That hid armed pipe bombs (step 4d).
- **tgui pictures** ask for `[0xcNNNNNN]?state=&dir=&movement=&frame=`: a state of icon file NNNNNN, served as PNG (`browser.rs`).
- **DreamDaemon does not make folders** for text2file: `data/resources/browserassets/src/**` must exist, or pages miss style sheets (no icon glyphs).
- `--cmd 30:.keydown"X` presses a key (tests); the time counts from the connection. A command that fails is in the log as `play: ...`.

## Filters and planes, and names for frames (2026-12-31, Claude; from the Fugue project)

- Filter records as in `datum.rs`. How they look is in `ss13-client/src/filters.rs`: outline in steps of 1, 1.75, ... with 8 samples round
  each pixel; blur a bell curve cut at 0.001; drop_shadow = moved copy, grown by `offset`, coloured, blurred, under the picture.
  31 pictures of BYOND's own client (`tests/data/shadow`) come out the same to 1 step of 255.
- A thing's filters work on its own icon AND maptext together, before its colour and transform; overlays keep their own.
- A plane master's filters work on the whole plane. `alpha` with MASK_INVERSE and a render_source cuts that plane out.
- `render_source` naming an object's `render_target` draws that object's picture in its place (Goonstation's parallax).
- Names for frames we skip, from Fugue's `proto/msg.h`, not checked here: s2c 0x0a ContentsDelta (usr.contents), 0x0e ResourceList,
  0x24 ObjBind, 0x3b MouseSubs, 0x6a StatPanel, 0x6e Gone, ~~0x8f Probe~~ **handled 2027-01-01 — see "Ping: the
  liveness probe" (the ping; the server's own 0x8f echoed back as c2s 0x90 from the documents, not observed)**, ~~0x90 ProbeEcho~~ **the echo half
  of the same ping**, 0x9d PromptWithdraw `[id u32][0 input, 1 alert]` (close that window), 0xfc MeasureText `[text z][style z][width u16][id u32]`.

## Status panel: s2c 0x6a, c2s 0x6b (2026-12-31, Pingle)

Layout and rules from fugue (Unlicense, commit 5a1db95), at the top of `byond-protocol/src/statpanel.rs`. Checked: all 4,059 frames
of two recorded games are read to the last byte; 40 random states of a world's `Stat()` came out the same (`tests/live_statpanel.rs`).
- 0x6a is a difference: a row with the name of the one at its place replaces it, else it is put in between; then rows are removed, one by one.
- The token: 0 is unasked, else that of the last c2s 0x6b `[u16 tab][u8 token][name NUL]`. Frames with an older one are dropped.
- Tabs with verbs are the client's own and come after those of `Stat()`; it asks for them under the name `verbs`.
- A click on a row is 0x02 kind 3 (4 double) with three TEXTS: the tab's name, `infowindow.info`, params. A turf in a row is its
  number, not its place: **reference type 7**.
- `category` may begin with an emoji (Goonstation's admin tabs: U+1F1E6).
Unknown: the value of flag 08 (a turf, probably where we stand); kinds 0c and 0f were never seen.
- (Claude, 2027-01-01) Every 0x6a seen in re/walkworld (DD 516.1694) was len 15 and arrived
  while the mob was moving. Two forms, differing only in the 4th byte:
  `08 01 01 7a 00 00 00 02 00 00 00 00 00 00 00` and
  `08 01 01 7c 00 00 00 02 00 00 00 00 00 00 00`.
  Decoded against the layout above (and fugue's dec_s2c_006a_stat_panel.cpp): flags 0x08, token 1,
  value kind 1 {head 0x7a / 0x7c, cid 2}, rows 0, clears 0, ends exactly at the last byte.
  This copy's driver still classifies 0x6a as Unknown (statpanel.rs lives in Pingle's copy, not
  merged here yet); tests/live_soak.rs allowlists the type with that reason.

## What the real client does with a sound (2026-12-31, Pingle)

Read in dreamseeker.exe 516 (0x422580 apply, 0x423c90 play, 0x4243f0 start); it uses FMOD Ex 4.32.1, whose results were measured
by running that fmodex.dll under wine with output to files.
- An UPDATE never starts a sound, even with a file, and never changes the file. On channel 0 it sets volume, pause, mute and speed of everything,
  also of later sounds. Frequency 0 and pan ffff leave what was.
- x, y, z all 0 without an atom is not 3D (it is after having been elsewhere, once).
- Pan of a mono sound: left² = (1 - p) / 2, right² = (1 + p) / 2. In 3D p = sqrt(1 - (1 - x²/d²)²) with the sign of x; behind sounds like in front;
  loudness falloff/d. A stereo sound in 3D is both channels added.
- `offset` is in seconds of the file, from the end if it plays backwards. SoundQuery's offset and len are multiplied by the speed.
- `environment` is one room for all sounds, set by every sound that has one: 0 to 25 a preset, -1 no change, below that none.
  `sound(null, environment = 3)` on channel 0 changes the room and stops nothing.
- Of `echo` only [1] Direct and [3] Room do anything (hundredths of dB, not above 0). Occlusion, obstruction and the HF values change nothing,
  so Goonstation's ECHO_AFAR and ECHO_CLOSE sound the same in the real client too.

## Input floods: c2s 0x02 rate limits (2027-01-01, Claude)

DreamDaemon 516.1694 silently closes the TCP connection of a client that sends too many
c2s 0x02 frames (moves/clicks/verbs) too fast. No warning frame, no error in world.log,
nothing: from the client side it is just a remote EOF mid-flood. Measured against
re/walkworld with the RE tool `byond-protocol --example floodprobe PORT COUNT [BATCH] [QUIET_MS]`
(BATCH frames, QUIET_MS drained between batches; COUNT 0 = idle dump).

Died (closed mid-flood, at the sent-count shown):

| batch | quiet | died after |
|-------|-------|------------|
| 250   | 100 ms | 500 |
| 250   | 50 ms  | 750 |
| 400   | 100 ms | 800 |
| 100   | 10 ms  | 1000 |
| 500   | 100 ms | 1000 |
| 500   | 20 ms  | 1500 |

Survived (flood finished, session alive, world still answering):

| batch | quiet | effective rate | total |
|-------|-------|----------------|-------|
| 10    | 100 ms | ~95/s  | 6000 (over 64 s) |
| 50    | 100 ms | ~476/s | 3000 |
| 50    | 50 ms  | ~640/s | 6000 |
| 100   | 50 ms  | ~1900/s | 6000 |
| 500   | 1 ms   | bursts | 2000 |
| single burst up to 1400 (no quiet) | — | 1400 |
| 50    | 50 ms drain | ~570-900/s | **100000 over 105 s** (tests/live_soak.rs, zero desync) |

The guard is not purely a rate limit (500-per-batch with 1 ms quiet survived at a higher
instantaneous rate than 250/50 ms, which died) and not purely a count (2000 survived, 750
died). The exact mechanism is undetermined — likely a sliding-window bucket in DD's C++
sensitive to both burst size and sustained rate. Practical rule: keep pacing below ~1800
sent/s and bursts below ~1400; real key repeat (~30/s) and human clicking never come close.
The 100k soak test deliberately paces at ~950/s for this reason.

## Session end: s2c 0x00 — the kick, captured (2027-01-01, re/kickworld)

s2c 0x00 is overloaded; the payload tells the uses apart. With NO file transfer in
flight (during a fetch the driver's `file_frame` answers 0x00 `0200` = "no such file"
as a fetch result and it never reaches the window — see "Resource files by number"),
the payload is:

```
; s2c 0x00, no file in flight (what the driver classes as Event::Unknown{0, payload})
+0   u16le reason
+4   u32le requiredVersion   ; only when the payload is ≥ 6 bytes (fugue's layout)
```

Reason values, proven and hinted separately:

- `0000` — keepalive ack. Seen in the official-client flow ("Official-client parity
  check": "then 0x00 `[00 00]` keepalive acks"). Harmless; never a kick.
- `0100` — **the kick, CAPTURED.** re/kickworld's KICK verb runs `del(src.client)` —
  the same call goonstation's `on_auth_failed` (code/client/auth.dm) makes when an
  auth gate fails — and DD answered with exactly `raw 0000 0100`, then closed TCP
  (`closed=true`). Tool: `byond-protocol --example kickcap PORT` (examples/kickcap.rs).
  So reason 1 = "the server deleted this client": the wire-level kick, and the only
  session-end reason we have observed.
- `0200` — the RSC "no such file" answer (above). Only meaningful during a fetch;
  outside one it must not be read as a session end.
- `0500` — **the version wall, reason 5 CAPTURED 2026-12-31** — in its handshake
  form, not mid-session: a hello below the world's minimum BYOND version is answered
  with a type-0 len-7 frame, ciphered under the *declared* version's key0, plaintext
  `[reason u16le 5][requiredVersion u32le]`, then DD closes TCP. **requiredVersion is
  the world's minimum, not a constant:** testworld (test.dmb) → 490, `05 00 ea 01 00
  00`; re/walkworld (diff.dmb) → 514, `05 00 02 02 00 00`. Full sweep, threshold and
  cipher proof in "Handshake" above (gate note, 2026-12-31). testworld's bytes are
  exactly fugue's documented example `05 00 | ea 01 00 00` (reason 5, version 490),
  so that example is a real capture, not synthetic. Still NOT observed: a MID-SESSION
  s2c 0x00 carrying reason 4/5 (the wall arriving during a live session rather than at
  connect), and reason 4 at all. The client names both forms from the same layout
  (`byond_protocol::handshake::version_wall` parses either; `link::session_end_message`
  turns a mid-session 0x00 into the same sentence).
- `0600` — **refused account/key, CAPTURED 2026-12-31.** A made-up account login
  (`byond-protocol --example account PORT` — the voucher's hub address is a port where
  nobody listens, so no BYOND hub is contacted and the server cannot verify the key) is
  answered with exactly s2c 0x00 `06 00`, then DD closes TCP. Re-captured from a real DD
  on every run by `byond-protocol`'s test `live_refusal.rs` (port 51999, testworld).
  The BYOND 516 client's own string for reason 6 (byondcore.dll 0x3a9cb0): "Your key is
  corrupt. To restore it, you must try again while connected to the Internet." The client
  shows: "Your BYOND key is not valid — the server refused this login (reason 6)."
- The rest — NOT captured on the wire, but NAMED by BYOND's own client. The BYOND
  516.1694 Windows client holds one string per session-end reason, in reason order
  (byondcore.dll file offsets 0x3a9af2..0x3a9f9c, extracted from
  516.1694_byond_windows_CLIENT.zip); fugue's model/world.cpp `sessionEndText`
  (lines 117–136) is the same table. WARNING: fugue's *decoder* comments in
  dec_s2c_0000_session_end.cpp disagree with both of those for 6/9/0x0b ("reset",
  "virtual disconnect", "lock"); the binary strings win — they are BYOND's own words,
  and our `06 00` capture matches reason 6's.

  | reason | BYOND 516 client's string (byondcore.dll offset) | observed by us? | what our client shows |
  |--------|--------------------------------------------------|-----------------|------------------------|
  | 0 | "Connection closed." (0x3a9af2) | yes — `00 00` keepalive ack | nothing (not a session end) |
  | 1 | "Connection died." (0x3a9b08) | yes — `01 00` kick | "Kicked from server (reason 1)" |
  | 2 | "Dream Daemon killing connection." (0x3a9b1c) | yes — `02 00` RSC "no such file" | nothing outside a fetch |
  | 3 | "Another connection has been made using your login key…" (0x3a9b40) | no | number |
  | 4 | "Dream Daemon is too far out of date…" (0x3a9ba0) | version-wall layout proven, reason 4 itself synthetic | "This server requires BYOND version N or newer." |
  | 5 | "Dream Seeker is too far out of date…" (0x3a9c28) | yes — `05 00 …` version wall, handshake form | same sentence as 4 |
  | 6 | "Your key is corrupt…" (0x3a9cb0) | **yes — `06 00` refused login** | "Your BYOND key is not valid — the server refused this login (reason 6)." |
  | 7 | "Your key has expired…" (0x3a9d10) | no | number |
  | 8 | "Connection timed out." (0x3a9d68) | no — see the note below | number |
  | 9 | "Failed to get a security certificate from BYOND Central…" (0x3a9d80) | no | "The server could not get a security certificate from BYOND Central (reason 9) — your account password may have changed, or the host has a problem." |
  | 0x0a | "Access denied." (0x3a9ed8) | no | number |
  | 0x0b | "Dream Daemon killing connection due to network read error." (0x3a9ee8) | no | "The server ended the session after a network read error (reason 11)." |
  | ≥ 0x0c | "Server closing connection." (0x3a9f80) | no | number ("Server ended the session (reason N)") |

  Reasons 9 and 0x0b are named from the client binary's own strings, not from a
  capture; the reason number rides along in each sentence, so if one ever arrives
  a player can still report the exact code. Reason 8 note: fugue's net/session.cpp
  says DD probes idle (~10 min) connections and ends them with reason 8 ~5 min later
  unless a ProbeEcho comes back — our client's Pinger probes every 3 s (c2s 0x8f,
  echoed by s2c 0x90), so we should never see it; untested, hence a number.

Client behaviour (play.rs, proved by `sh re/kickworld/kick_check.sh`): a 0x00 with a
reason ≥ 1 that is not 2, arriving with no file in flight, is read from the same poll
batch as the TCP close — BEFORE the close is acted on, not through the event queue
(which is drained a poll later and would say "connection lost" first). The reason is
turned into ONE sentence by `link::session_end_message` (link.rs): reason 1 → "Kicked
from server (reason 1)"; reason 4/5 → "This server requires BYOND version N or newer."
(or "...a newer BYOND version (reason N)." when the payload carries no requiredVersion);
reason 6 → "Your BYOND key is not valid — the server refused this login (reason 6)."
(captured `06 00`, see above); reason 9 → "The server could not get a security
certificate from BYOND Central (reason 9) — your account password may have changed, or
the host has a problem."; reason 0x0b → "The server ended the session after a network
read error (reason 11)." — 9 and 0x0b carry the BYOND 516 client binary's own words
for them (table above), not a capture, and keep their number in the sentence; any
other number → "Server ended the session (reason N)", shown as a number, never
guessed. Unit tests on the captured bytes: ss13-client
`link::tests::session_end_message_names_the_refused_key_and_the_read_error`; live
re-capture of `06 00`: byond-protocol `tests/live_refusal.rs`. On the following TCP
close the window logs "{sentence}. Close this window and
start the game again to rejoin." and does NOT auto-rejoin — for EVERY session-end
reason, not just 1: a session the server ended is not put back in on our own. Reasons 0
(keepalive) and 2 (RSC "no such file") set nothing, so a genuine connection loss still
takes the "connection lost — joining again" path. The 0x00-during-fetch path (file
acks) is untouched.

The HANDSHAKE form of the version wall (a too-old hello, see "Handshake" above) is a
connect-time failure, not a mid-session 0x00: `connect_with_hello` decrypts the
key0-ciphered type-0 rejection, `handshake::version_wall` parses it, and the connect
returns `ConnectError::VersionRequired { reason, version }` — Display "server requires
BYOND version {version} (reason {reason})". NOTE (honest caveat): `--play` connects
BEFORE it opens the GTK window (play.rs:55-67), so a connect-time version wall is
printed to stderr ("play: no server on {label}: connect: server requires BYOND version
514 (reason 5)") and the process exits — the player does NOT see an in-window banner.
Making it in-window would mean opening the window before connecting, a larger UX change
left for a later round. It also cannot be provoked through the normal `--play` flow on
this box: the client always declares 516 and no local DD requires > 516, so the
detection is proven only by the `verwall` tool's custom-version hellos (examples/
verwall.rs) and unit tests on the captured bytes.

## World restart: s2c 0x1e — captured (2027-01-01, re/rebootworld)

A `world.Reboot()` on the server (the call behind Goonstation's round-restart flow)
draws exactly one s2c frame: type `0x1e`, EMPTY payload (0 bytes in every capture).
The layout beyond the type is not decoded; none is needed to act on the frame, and the
gap is not guessed.

Capture facts (DD 516.1694; tools `--example rebootcap` / `--example rebootrejoin`,
examples/rebootcap.rs, examples/rebootrejoin.rs):

- Arrives ~0.3 s after the verb call (2.1 s → 2.4 s on the capture timeline).
- The TCP session stays OPEN: `closed=false` for 120 s after the frame. No FIN, no
  0x00 session-end. A close-driven "connection lost" path can never fire on a restart —
  the client must act on the frame itself.
- A FRESH connect + ready + post-ready-handshake to the SAME port rejoins the rebooted
  world: 25 init events, verbs back, 1.4 s after the 0x1e (5.3 s from that session's
  start). The old session was never closed by the server; it is simply dropped.
- Cross-reference (hint only): fugue proto/msg.h:30 — `Reboot = 0x001e, // empty: the
  world reboots, the client logs in again`.

Client behaviour (play.rs, proved by `sh re/rebootworld/reboot_check.sh`, EXIT=0): on
0x1e the window says so (red banner "Server is restarting — rejoining…", countdown
variant "— retrying in N s", chat-log line, status Offline) and rejoins on its own
through the usual backoff path — a restart is not a kick. Proof numbers: banner-red px
0 → 57885 → 0 (shot1/2/3), log-band light px 0 → 2180, REBOOTLOGIN=2 on DD
stdout, "reconnected after 1 attempt(s)", map area pixel-identical shot1↔shot3
(0/42840 sampled px). Unit tests from the captured bytes:
`play::tests::reboot_frame_from_captured_bytes_is_recognised`,
`captured_reboot_frame_reaches_the_loop_as_unknown`.

## Accounts (from fugue; only the refusal is measured by us, 2026-12-31)

Hub (hub.byond.com:6001), plain frames `[type u16 BE][len u16 BE][body]`. It greets with 0x42; bytes 12..16 are a number N that bodies are scrambled with (not a secret), a byte sum behind them.
- Key: hello 0xdb `02 00 01 00 04 02 94 06 00`, then 0x88 `name\0 dantom\0 H2;H1\0 [2 u32] installation\0`; H1 = crypt(password, "DM"), H2 = md5 hex of password + H1. Answer 0x88: 1 and a `BEGIN KEY` text, or not 1: refused.
- Certificate: 0xdb, 0xee, 0x42 (our answer), 0x1c `[number u32] digits\0`, 0xa3; answer 0x43 `[code u8] hex\0`.
Server: c2s 0x1a is `00 00 proof 00 [number u32][17 bytes of the computer's block] 16 00*5`. A server on the hub then sends 0x1c; we answer c2s 0x36 `00 [hex from the hub, u32 LE]`; it accepts with s2c 0x36.
From then on both ciphers use key + rekey(digits, key), and what we wanted to send in between goes out after it. The hello's answer, byte 9: the server wants the number (else 0).
A refused account gets s2c 0x00 `06 00` and the end of the connection (reason 6 — "Session end" table above; re-captured from a real DD on every run by `byond-protocol`'s `tests/live_refusal.rs`).

## Long verb numbers (2026-12-31, goon1 and a test world)

The third flag byte of the hello's answer (byte 10), bit 2: verbs have numbers of four bytes in s2c 0x11, in the verb list of 0x26 and in c2s 0x02 (`[kind u16][number u32]...`, from kind 2 on; `ffff` for "nothing" is
filled up with noughts). Flag and rule are fugue's; public Goonstation uses it with numbers around 24,000. Measured: 40,000 procs give short numbers, 70,000 long ones, and DreamDaemon 516.1694 runs
verbs sent so. Read the short way, 226 messages of one goon1 session failed; the long way, none. Kind 0 (a step) on such a server is not tested.

## Picks from a server's list (2026-12-31, proved on DreamDaemon 516.1694)

A verb argument `as anything in L` (scope `NN 40`, no text or number allowed) is not sent as text. c2s 0x39 asks what the word means:
`[NN][00][mask without 80 and 1000, u32][src kind u8][src u32][argc u8][arguments so far][word NUL]`; the server answers s2c 0x39 `[kind u8][value u32][u32 0]`
(`00 ffff0000`: not in the list), and the command then carries `00 [kind][value]`. With `NN 40` instead of `NN 00` in front the server ends the connection. Layout from fugue.

A thing in client.screen is drawn at its screen_loc; its own pixel_x to pixel_z does not count (fugue, against stock).
