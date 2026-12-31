# Nearby

kōan apps on the same network see and control each other directly, with no server between them and whichever account each is signed in as. A nearby connection carries the same messages as the [link](link-protocol.md); this page covers what differs: discovery, the encrypted connection, how a peer is recognised, and what it may send.

## Discovery

An app that is discoverable listens on `devices.port` (default 5626, "koan" on a phone keypad) and announces itself as `_koan._tcp` under its device name. The port is fixed so that addresses typed into other devices keep working; if it is taken, the app binds an ephemeral port and announces that.

| TXT key | Value |
|---------|-------|
| `id` | The device's id, the same id it links to its server with |
| `platform` | `macos`, `ios`, `tvos`, `android`, `linux` |
| `server` | The signed-in server's address, without a trailing `/`. Only when signed in, for an `http(s)` address without credentials, query or fragment that is not loopback, and only if `server=<address>` fits the 255-byte TXT entry |

The Apple apps register and browse with `dns_sd`; the Android app with `NsdManager`. The terminal UI has no discovery and dials only addresses. An app announces itself only while it listens, which needs `devices.nearby` and `devices.discoverable` on, and on iOS the app to be findable (see `quiet.rs`).

Each app dials every device it finds, and every address in `devices.addresses`, which is how a tailnet without Bonjour is reached. A bare host is dialled on port 5626. A device is known by its `id`; an announcement with no `id` is known by its service name, and a typed address by itself. Failed dials back off from 2 to 60 seconds. A device reached on an earlier run is dialled at its last address before Bonjour announces it. Once Bonjour has announced any device in this run, a remembered device that it has not announced and that has not answered with a `hello` stops being dialled when its backoff reaches 60 seconds, and an announcement starts it again. Where nothing has been announced, as on a network that filters mDNS, remembered devices are dialled every 60 seconds for as long as they are remembered.

## Transport

A WebSocket inside TLS 1.3, on the port announced, at path `/` with no query. Each text frame holds one JSON object; binary and control frames only count as liveness. The listening end reports and the dialling end commands.

A connection silent for 45 seconds is pinged, and hung up after another 45 without an answer. The TCP connect times out after 3 seconds, and the TLS and WebSocket handshakes after 10 together. Either end closes a connection that sends a message or frame over 256 KiB, or over 8 MiB once the other end is [known](#who-the-peer-is) to be one of the account's devices or shared with it. That is some 6,000 tracks in a command to or from a stranger, and 200,000 otherwise. Only the account's own devices are sent more than 256 KiB: a share is listed to the grantee's devices alone, so the shared device takes them for strangers. A command too long to send fails. A listener cuts the `state` it sends to fit: `downloads` are left out first, then the far end of `queue`.

A listener serves at most 32 connections at once, 4 from any one address, and hangs up on any beyond them. At most 16 may be strangers that have finished their handshakes, and at most 8 may be unfinished: a ninth is let in, and the one that has been at it longest is hung up on. The remaining 8 places are therefore kept for devices that are known. The limits stop connections that are opened and left. They do not stop a machine that keeps opening them from many addresses, as IPv6 allows, from pushing a device's own handshake out before it is done.

### TLS

| | |
|---|---|
| Version | TLS 1.3 only |
| Key exchange | X25519MLKEM768 only |
| Authentication | Both ends, each with its device key as a raw public key (RFC 7250) |
| Signatures | ML-DSA-65 (`mldsa65`, 0x0905) only |
| Not used | Certificates, server names, session tickets, resumption, early data |

A device key is an ML-DSA-65 keypair (FIPS 204), the one [`deviceKey`](link-protocol.md#connecting) registers with the server. A device that is not signed in with an API key has none, and presents one made when the app starts and kept nowhere. So does a device whose own key is not yet in the `deviceKeys` its server sent, under its id: somebody who saw it on the network could otherwise register it before the device did. The connections it had are hung up once the key is listed, and opened again with it.

The listener asks for the dialler's key and does not insist: a dialler that offers raw public keys and has none to sign with by ML-DSA-65 is connected without one, and is a stranger. One that does not offer raw public keys fails the handshake. A listener that cannot sign with ML-DSA-65 is not connected to.

A finished handshake proves that the other end holds the private half of the key it presented. It does not say whose key that is, so any key is let through, and what the peer is follows from [the next step](#who-the-peer-is). A connection to a stranger is encrypted and not authenticated: a device placed between two strangers can read and change what passes.

### Older apps

Apps up to 0.90.0 speak a plain WebSocket on the same port, and some of them a handshake of their own inside it (`nearbyAuth`, `nearbyProof`, `nearbySigned`), which is no longer spoken. They are strangers, whatever they send.

A listener tells the two apart by the first byte: `0x16` begins TLS, and anything else is taken for a plain WebSocket. A dialler begins with TLS. If the listener hangs up, or answers with something that is not TLS, the dialler connects again and opens a plain WebSocket. It does not after a listener that answered in TLS and then failed, or that said nothing before the time ran out. Anybody on the network can bring the fallback about, and gains nothing by it: a plain connection carries no key, so its peer is a stranger.

## Who the peer is

1. The listener sends `hello`:

   ```json
   {"type":"hello","id":"…","name":"Living room","platform":"macos",
    "library":"5d41402abc4b2a76b9719d911017c592","acks":true}
   ```

   `library` is the hex MD5 of the signed-in server's address, lowercased and without a trailing `/`: the address the server gives as `serverUrl` on `ping` (see [Server extensions](server-extensions.md#the-servers-address)), else the one the device signed in with, or `null` when signed out. Two devices with the same `library` share track ids, so music can move between them. `acks` says the listener answers commands sent with an id ([acks](link-protocol.md#acks)).

2. The dialler looks up the id in `hello` together with the key the listener proved. If it takes the listener for that device, it answers `{"type":"nearbyHello","id":…}` with its own id, before any command and over TLS only. Otherwise it hangs up.

3. The listener looks up that id with the key the dialler proved. Only a connection's first message can be `nearbyHello`.

A peer is one of the account's devices, or one shared with it, only when the id it states and the key it proved are in one entry of the `deviceKeys` its server sent. Neither will do alone. A device of the account can otherwise pass for another of them, and a connection relayed by a device in the middle can be taken for one with somebody else (RFC 9846, appendix F.9). An entry with no `owner` is the account's own device; one with an `owner` is shared by that account. A device id is the client's own choice, so an id can be in one of each: it is then the account's own device's, and the entry with an `owner` counts for nothing. A list older than thirty days is not trusted.

Until a dialler is known to be a stranger or a device, it is sent nothing but `hello`:

- One with no key, or with a key in no entry, is a stranger from the start.
- One with a listed key has 10 seconds to state its id. If it does not, or sends something else first, or the id is another entry's, it is a stranger.

A dialler hangs up on a listener whose id is a listed device's when the key does not go with it. It does so before the listener takes the device's place, so a stranger using a device's id cannot keep the device out. A listed device on 0.90.0 or earlier has no key to show, and so is hung up on as well. A device nobody lists is taken at its word as a stranger.

This is asked again at each command and report, and when the list or the device's own key changes. A connection whose answer has changed is hung up, and the dialler dials again at once if it was the one to notice. A key revoked, a share withdrawn or a list grown too old therefore ends what an open connection may do as well as a new one.

## What a peer may do

| Peer | How it is known | What it may send |
|------|-----------------|------------------|
| The account's own device | Its id and key are listed together, with no `owner` | Every command a device may relay through the server (`LinkCommand::relayable`), and `watchLevels` |
| A device shared with this account | Its id and key are listed together, with an `owner` | The playback set |
| Anyone else, under **Full control** (`devices.nearby_control = "full"`, the default) | Neither of those | The playback set |
| Anyone else, under **Playback only** (`"playback"`) | Neither of those | The stranger's set |

`watchLevels` is taken from every peer, whatever its class: levels say no more than the state it already sees.

The **playback set** (`LinkCommand::allowed_playback`): `play`, `enqueue`, `playNext`, `remove`, `clear`, `jumpTo`, `seek`, `pause`, `resume`, `next`, `previous`, `playItem`, `removeItems`, `moveItems`, `insert`, `undo`, `redo`, `shuffle`, `repeat`, `sleepTimer`, `handOff`, `setOutput`, `refreshOutputs`, `setRendererVolume`, `setPreset`, `watchLevels`.

The **stranger's set** (`LinkCommand::allowed_nearby`) is the playback set without `setOutput`, `refreshOutputs`, `setRendererVolume` and `setPreset`: where the sound goes reaches into the room and the config. Under Playback only, the listener also leaves `outputs` out of its state.

Neither set includes anything that touches the library, the files on disk, or the account's favourites, playlists or history, and none of the server's news (`devices`, `deviceKeys`, `shares`, `shared`, `forgotten`, `historyChanged`, `dspProfilesChanged`, `levels`, `acked`) is taken from the network. A command the peer's class does not allow, sent with an `ack`, is answered `{"result":"refused","reason":"not allowed from this network"}`.

A listener takes commands that name tracks from a connection at no more than a burst of 16, then 4 a second; each costs a library lookup and may start a sync. Every command also counts against a second allowance for the connection, a burst of 200, then 50 a second: each is queued for the player, and a dragged seek bar stays well under it. One over either rate is dropped, and answered as failed ("too many commands at once") when sent with an `ack`; its id is not remembered. So is a stranger's command with an `ack` while 8,192 ids are remembered from all sources.

Addresses in `devices.refused` are hung up on at once, and Disconnect in Settings holds a device off by address, and by id if it is one of the account's own.

## Reports

The listener sends `state` whenever it changes beyond the playhead moving, `levels` while watched, and `ack` for commands sent with an id, all as on the link. A dialler that finds its own `id` in a `hello`, from a listener that proved this device's own key, stops dialling that address. Its own `id` from any other listener is a claim not proved: it hangs up, and tries again later. A second connection to an id already connected is hung up as a duplicate.
