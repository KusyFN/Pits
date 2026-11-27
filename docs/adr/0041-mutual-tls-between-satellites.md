# ADR 0041: Members of a satellite group call each other over mutual TLS

Status: proposed (2026-12-02), built (2026-12-02). Amends ADR 0026 (`PeerService` leaves the
dashboard's listener, `Join` no longer sends the key in the clear, member
entries carry a key hash), ADR 0005 (the listener's callers), ADR 0021 (a
key in the mDNS record) and ADR 0029 (a removed member's calls).

## Context

- `PeerService` (ADR 0026) is plain HTTP on the dashboard's listener. Every
  call but `Join` is signed with HMAC-SHA256 under the group key, but
  nothing is encrypted: a message's text, a tool call and its result, and
  the member list cross the LAN readable.
- `Join` sends the group key in the clear (ADR 0026). Anyone who saw an Add
  holds the key for as long as the group lasts: the key never changes.
- A removed member keeps the key and can still call the others (ADR 0029).
- ADR 0037 (proposed) carries a call's signalling over `PeerService`, and
  derives its audio keys from the group key, so whoever saw an Add can
  decrypt a call.
- rustls 0.23 with `ring`, and tokio-rustls, are already in the build
  (pinna-http), without `aws-lc-rs`, whose C library the static musl build
  avoids.
- connectrpc 0.9.1, which pinnad's Connect services already use, has TLS
  helpers: `connectrpc::axum::serve_tls` (feature `server-tls`) and
  `HttpClient::with_tls` (feature `client-tls`). Both features depend on
  rustls and tokio-rustls with their default features, which turn on
  `aws-lc-rs` for the whole build (checked 2026-12-02 with `cargo tree`).
  Without them, connectrpc still takes any client transport (its
  `ClientTransport` trait, implemented for any tower service), and a
  handler reads the request's extensions (`ctx.extensions()`).
- No certificate authority issues certificates to satellites on a LAN, and
  a `.local` name proves nothing: anyone on the LAN can answer for it
  (ADR 0029).

## Decision

### Each satellite has its own key

- **A satellite makes a TLS key the first time Satellite group is switched
  on**: ECDSA P-256 from `ring`'s secure random generator, kept in
  `secrets.toml` (mode 0600, ADR 0017). The dashboard never shows it.
- **Its identity is the key hash**: SHA-256 of the public key's
  SubjectPublicKeyInfo. Leaving a group keeps the key; a factory reset
  wipes it with the other secrets.
- **The certificate is made from the key at each start**, self-signed, with
  `rcgen`. Its names and dates mean nothing, and nothing checks them: a
  peer is known by its key hash alone.

### `PeerService` runs over TLS on its own port

- **Its own listener, port 6054/tcp**, IPv4 and IPv6, TLS 1.3 only, while
  Satellite group is on.
- **pinnad terminates TLS itself, with tokio-rustls and `ring`**, rather
  than with connectrpc's TLS features, which would bring `aws-lc-rs`. Its
  accept loop hands the client's key hash to the handlers as a request
  extension; its client is a `ClientTransport` that opens a TLS connection
  pinned to one member's key. connectrpc still does the RPC on both sides.
  If connectrpc's TLS features stop requiring the default providers, pinnad
  can switch to them. The dashboard's listener no longer serves
  `/pinna.v1.PeerService/` (amends ADR 0005 and ADR 0026). Developers can
  move the port in `pinnad.toml`, so two pinnads can run on one host.
- **Both sides show their certificate, and are known by its key hash.**
  - The caller pins in the handshake: its verifier accepts only the key
    hash in the member's entry, so nothing of the call is sent to another
    key. A mismatch counts as unreachable, never as a refusal, and never
    makes a satellite forget (ADR 0026). A member that was factory reset
    has a new key and looks unreachable until it is added again.
  - The member being called accepts any key that proves itself in the
    handshake, since it can't know the caller yet, and looks up the key
    hash before it reads the call. A key that isn't the caller's entry's
    is refused with "This satellite doesn't know that key for Kitchen.",
    an unsigned Connect error, as ADR 0026's refusals are.
- **Why TLS here, when the dashboard has none** (ADR 0029): a browser
  needs a certificate an authority signed, for a name it can check. A
  member needs neither: both ends are Pinna, and each knows the other's
  key hash from the member list.
- **The mDNS record names the port**: `peer_port=6054` beside `group`
  (amends ADR 0021). `PeerSender` carries it too, so a call-back reaches a
  newcomer the search hasn't listed yet (ADR 0026).
- **No plain-HTTP fallback.** A satellite whose record has `group` but no
  `peer_port` runs an older Pinna. The Satellite group page lists it with
  "Update Pinna there", and nothing calls it.

### The member list carries each key hash

- **`PeerMember` gets `key_hash`**, 32 bytes. The list's rules don't change
  (ADR 0026): for each MAC, the entry with the higher version wins, its key
  hash with it.
- **Add pins the newcomer's key.** The member that adds sends `Join` over
  TLS, takes the key the newcomer showed in the handshake, and writes its
  hash into the newcomer's entry. The newcomer takes the adder's key hash
  from the handshake, and the others' from the list in `Join`.
- **The group key no longer crosses the LAN in the clear.** It travels only
  inside `Join`, over TLS.
- **Add trusts the first key it sees.** Someone who only listens on the LAN
  learns nothing. Someone who can intercept the Add and answer in the
  newcomer's place at that moment gets the key. Comparing a short code on
  both dashboards would close that, and is left out.

### Groups that exist today move over by themselves

- After the update, entries have no key hash. **A member with no key hash
  is only asked for its list** (`GetGroup`), never sent a message or a tool
  call. Its answer, signed with the group key, pins the key it showed in
  the handshake.
- **A call from a member whose entry has no key hash**, with a valid tag,
  pins the caller's key the same way.
- Pinning raises the entry's version, so the hash reaches every member at
  the next minute's exchange. A removed entry is never pinned. Once an
  entry has a key hash, only a newer version of the entry (a new Add)
  replaces it, or its removal, which wins at an equal version as before
  (ADR 0026).
- The once-a-minute exchange asks every member for its list, so a group
  moves over within about a minute of its members being updated.

### What it protects

- Messages, tool calls and their results, the member list, and ADR 0037's
  call signalling travel encrypted, between keys the group has pinned.
- **A removed member is shut out of `PeerService`** as soon as the removal
  reaches a member: its messages, tool calls and lists are refused there
  (amends ADR 0029). It can still ask for the list (`GetGroup`), whose
  signed answer tells it it was removed (ADR 0026). It still holds the group key, which seals the wake word
  claims (ADR 0026). A call's audio has no keys of its own (ADR 0037,
  revised 2026-12-05): it travels over TLS. Rotating the
  group key on a removal is left out.
- The HMAC envelopes stay. They carry the move-over above, and a call
  still needs both a pinned key and the group key.
- Wake word claims don't go over TLS: a lost TCP segment is sent again after
  200 ms or more, which is longer than the window. They are UDP datagrams,
  sealed with the group key (ADR 0026, amended 2026-12-02).

## Consequences

- Satellites in a group pass nothing readable on the LAN, and a key seen at
  an older Add stops being enough to call a member once every member has
  moved over.
- A group's members must all run this version to reach each other. During a
  rollout, updated members don't call older ones, and the reverse.
- New dependency: `rcgen`, with `ring`. pinnad names tokio-rustls itself,
  and owns about a hundred lines of accept loop and client transport that
  connectrpc's TLS features would otherwise provide. The size this adds to
  pinnad, and the handshake's time on an Echo Dot (2nd gen), are measured
  before the release.
- An open port, 6054/tcp, while Satellite group is on.
- Debugging a member's `PeerService` takes a TLS client with a key it has
  pinned; plain `curl` no longer reaches it.
- Left out: comparing a code at Add, rotating the group key, HTTPS for the
  dashboard.
