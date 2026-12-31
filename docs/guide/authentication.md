# Authentication

The API takes a short-lived access token or an API key. Auth is enabled by default.

## The first account

A new server has no accounts. Until one exists, its web UI sends sign-in to a setup page at `/setup`:

1. Start the server and find the line in its log that begins `No accounts yet`. It holds the setup code, and is written at start-up and again, at most once a minute, while the page is in use.

   | Where the server runs | Where the log is |
   |---|---|
   | Directly on a machine | the server's output, in its terminal or its service manager's log |
   | `docker run` | `docker logs koan 2>&1 \| grep 'No accounts yet'` |
   | Docker Compose | `docker compose logs koan \| grep 'No accounts yet'` |
   | Kubernetes | `kubectl -n koan logs deploy/koan \| grep 'No accounts yet'` |

2. Open `/setup` on the server (`http://localhost:4000/setup`, or any page, which redirects there), enter the code, and choose the admin's username and password.
3. You are signed in as that admin, and the page closes for good.

The code means the admin is whoever can read the server's log, not whoever reaches the page first: a database can be empty because a volume did not mount or a backup was not restored, not only on a new install. Further accounts come from that admin, by [invite](#invites) or from the Users page.

To make the admin from a shell instead, run `koan auth setup` against the server's config directory; `[graphql] setup_wizard = false` turns the page off. [The first account](headless-server.md#the-first-account) in the headless server guide covers Docker and Kubernetes.

## Quick start

```bash
koan auth setup               # the server's keys and the first admin account, or use the setup page
KOAN_SERVER__URL=http://localhost:4000 koan --headless --port 4000

# Sign in: returns an access token, a refresh token and its lifetime
curl -s -X POST http://localhost:4000/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username": "admin", "password": "your-password"}'

# Call the API with the access token
curl -s http://localhost:4000/graphql \
  -H "Authorization: Bearer $ACCESS_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"query": "{ libraryStats { totalTracks } }"}'

# When it expires, exchange the refresh token for a new pair
curl -s -X POST http://localhost:4000/auth/refresh \
  -H "Content-Type: application/json" \
  -d "{\"refresh_token\": \"$REFRESH_TOKEN\"}"
```

### Non-interactive setup (scripting/CI)

```bash
KOAN_USERNAME=admin KOAN_PASSWORD=secret koan auth setup
KOAN_PASSWORD=secret koan auth create-user --username alice --role user
koan auth delete-user alice --yes
```

`koan auth` never prompts when stdin is not a terminal, or with `--non-interactive`. Credentials come from `KOAN_USERNAME` and `KOAN_PASSWORD`, and a command missing one fails and names it rather than generating a password nobody sees. Deleting a user, regenerating the server's keys and `koan auth reset` need `--yes`. Nothing is saved to 1Password unless `--save-to-1password` is passed, since an unanswered prompt is not consent to write to someone's vault.

## CLI authentication

```bash
# Sign in to a kōan server; asks for the password (or reads KOAN_PASSWORD), and with
# two-step sign-in a code (or reads KOAN_CODE), and keeps the refresh token in config.local.toml
koan auth login --server http://localhost:4000 --username admin
```

`koan play --server <url>` signs in with the stored token when its `server`
matches `<url>`. Access tokens are short-lived; when the server refuses one,
koan spends the refresh token for a new pair and retries once. The server
revokes a refresh token on use, so each refresh writes its replacement back to
`config.local.toml`. Each replacement starts a fresh `refresh_token_ttl` (30
days by default), so a machine that connects that often stays signed in until
`koan auth logout`. A refused or missing sign-in stops
`koan play --server` at startup with the server's reason.

## User management

Admins manage accounts on the web UI's Users page, from the apps' Settings → People, over
GraphQL (`users`, `createUser`, `inviteUser`, `setUserRole`, `setUserPassword`,
`deleteUser`, which MCP clients can call too), or with the CLI.

The server keeps only an argon2 hash of each password, never a copy it can read
back, so no admin can see an account's password. A generated one is shown once,
when it is made.

### Signing in with a password

kōan's apps and terminal UI sign in to a kōan server with a username and
password once. The server lists the `koanSignIn` extension; seeing it, the
client sends the password as `p=enc:` to `/rest/koanSignIn`, over plain HTTP
too, and gets back an API key of the device's own, named after it. It keeps the
key in `config.local.toml` and not the password, which is never sent again.
Signing in again from the same device replaces that device's key, so a
reinstall leaves no unused key behind. Only the account's own password is
traded for a key: an app password or the shared secret is refused there (error
50), and the client then keeps it as typed and signs with it as a salted token,
as before. Against any other Subsonic server the password
is kept as before, and sent as a salted token over plain HTTP. A server that
refuses token sign-in (error 41) is reported as needing an app password or API
key. An account with [two-step sign-in](#two-step-sign-in) answers error 45,
and the client asks for a code and signs in again with it.

### Invites

An invite is a link carrying the server, the username and a token:
`https://koan.rocks/join/#server=…&username=…&invite=…`. On a device with koan
installed it opens the app, which trades the token for an API key of its own
(`/rest/koanJoin`, listed as the `koanInvite` extension), signs in with that key
and syncs the library with no further steps. Each device the link is opened on
gets its own key, named after the device, which appears under API keys and can
be revoked on its own. Elsewhere, koan.rocks shows the downloads and an Open in
koan button. The desktop app is not a universal link target, since a Developer ID
build carries no associated domains: there the page opens and its button hands
over through `koan://join`. Pasting the link into Server URL in Settings works
on either. The link is in the fragment, which browsers never send, so koan.rocks
does not see it.

The token is a JWT only this server can make or check, naming the account and good for
a week. Nothing is stored when one is made, so an admin can make another at any
time. It also carries a short digest of the account's password hash, so any
password change withdraws every link sent before it: a reset is how a link that
went to the wrong place is taken back. Links from servers older than tokens,
which carried the password, are no longer read.

Opening a link again on a device that already joined replaces that device's key
and revokes the old one, through `/rest/koanRevokeKey`, which revokes the key
the request signs in with.

The web UI and the Mac, iOS and Android apps show the link as a QR code, so a
phone beside the screen can scan it rather than receive an email. Anyone who
can see the screen, or a recording of it, can join with the code, so the code
carries a token of its own that lapses after ten minutes, as a device pairing
does. The link sent by email keeps the week-long token.

Every account, whatever its role, can sign in another of its own devices the
same way: the web UI's Account page and the apps' Settings → Account open with a
QR code of the account's own invite, minted afresh each time they are shown, so
a phone can be signed in by pointing its camera at the screen. Only an admin can
invite other accounts or reset a password.

Creating an account generates its password, and the email carries it once, for
the web UI and other Subsonic apps. Inviting an existing account sends only the
link. To give an account a new password, invite it with a reset (generated,
shown in the invite) or set one on the Users page, with **Set Password…** on
the account in the apps' Settings, or with `setUserPassword`. Any of them signs
every device out, invited ones included, since a password change revokes the
account's sessions and API keys.

Anyone can change their own password from the apps' Settings → Account, with
**Change Password…**, giving the current one. The device changing it stays
signed in: the server answers with a new key for it, as signing in does, and
the account's other devices sign out, and the server forgets them until they
sign in again. Both go through
`/rest/koanSetUserPassword`, listed as the `koanPasswords` extension. A wrong
current password counts against the account's sign-in budget (see below), even
from an app signed in with a key.

A device whose key was revoked, or whose password no longer works, finds out
the next time it syncs or asks the server what it offers (Subsonic errors 40,
41 or 44). kōan's apps then say so in Settings → Server and on their empty
pages, rather than waiting for a sync that cannot succeed, until the device
signs in again.

### Pairing a device

A device without a keyboard, such as the Apple TV app, cannot reasonably take a
password or a pasted invite, so it signs in by being approved from somewhere
that is already signed in. It opens a WebSocket at `/rest/koanPair` (listed as
the `koanPair` extension) with no credentials and is given a code, shown as
`XXXX-XXXX`, and a link, `https://koan.rocks/pair/#s=…&p=…`. Opening the link in
koan on a phone or Mac, typing the code under Settings → Devices → Pair a device,
or typing it on the server's `/pair` page asks "Sign in this device?"; approving
makes an API key on the approver's account, named after the device, and the
server sends it down the waiting socket. The device is told the moment it is
approved or declined; nothing polls. A pairing lasts ten minutes
(`KOAN_PAIR_TTL_SECS` in the server's environment changes that, for trying
expiry out) and lives only in the server's memory; a device that stops answering
the server's pings is dropped after 75 seconds rather than holding its pairing
open. An approval counts only once the key has reached the device: otherwise the
key is revoked and the approver is told it failed. Approving signs the device in as you, so approve only a
device you are setting up yourself: the name it shows is whatever it chose to
call itself. Every approval screen also says where the request came from: the
address the server saw (behind a trusted proxy, the client's, as the rate limits
use it), and whether that is on a private network or the internet. Private
means RFC 1918, shared (100.64.0.0/10, which Tailscale uses), link-local,
unique local or loopback. The classification is the server's view: with the
server on the same network, a television in the same room asks from a private
address and a request from the internet is worth declining unless you expected
it; with the server on the internet, every device at home asks from your public
address.

A reverse proxy or tunnel in front of the server must send `X-Forwarded-For`.
Without it the server sees the proxy's address, which is usually loopback or
private, so every request, from wherever, is shown as on your network.

`/rest/koanPair` refuses any request carrying an `Origin` header, which every
browser sends on a WebSocket and the apps do not: otherwise a web page someone
on your network visits could open a pairing from their address and read the key
sent when they approve it. One address, or one IPv6 /64, can have three
pairings waiting at a time.

Approving, declining and looking up a pairing need the account's own password
or an API key, not an app password or the shared secret, and an account that
tries too many codes no device is waiting with is refused for a minute;
[Pairing and invites](../reference/protocol/pairing-and-invites.md#the-approver)
has the full rules.

Pairing follows the shape of the OAuth device authorization grant (RFC 8628)
but not its protocol; [Pairing and invites](../reference/protocol/pairing-and-invites.md#rfc-8628)
has the mapping and the reasons.

The server sends no mail. Creating an account or inviting one produces the email
(plain text, rich text with a button, and a `mailto:`) for the admin to send
themselves.

The link points at the server's `server.url`, or at the address passed as
`server` (GraphQL) or `--server` (`koan auth invite`).

```bash
# List users
koan auth list-users

# Create a user (offers to generate a secure password, offers to save to 1Password)
koan auth create-user --username alice --role user

# Roles:
#   admin    — everything: user management, config, organize, device switching
#   user     — playback, queue, search, favourites, lyrics
#   readonly — browse library, view queue. No mutations.

# Reset a user's password (revokes their sessions, API keys and app passwords)
koan auth reset-password alice

# Change a user's role
koan auth set-role alice admin

# Print an invite: the link and the email to send it in
# (--reset-password also generates a new password and puts it in the email)
koan auth invite alice --server https://music.example.com

# Delete a user
koan auth delete-user alice
```

## Two-step sign-in

An account can ask for more than its password: a code from an authenticator app, a passkey or a security key. It is set up on the web UI's Account page, which suggests it while it is off; the apps' Settings link there. It needs nothing on the server: `server.url` is only needed for passkeys and security keys, below.

Turning it on ends every session, API key and app password the account had, as a new password does, so nothing signed in with the password alone stays signed in. The browser that turned it on is signed in again, having just shown both. Adding a second app or key later ends nothing.

### What signing in asks for

| Door | With two-step sign-in |
| --- | --- |
| Web UI sign-in | The password, then a code, a security key or a recovery code. A passkey signs in on its own, with no username or password. |
| The apps and the terminal UI (`koanSignIn`) | The password, then a code or a recovery code; the app asks for one when the server says so. The device keeps the API key it is given, as before. An account whose only second factor is a passkey or security key, which apps cannot use, signs its apps in with an invite or pairing from a signed-in device, or an API key, rather than spending recovery codes. |
| `koan auth login`, `POST /auth/login` | The password and `code`. Without one, `/auth/login` answers 401 with `"second_factor": true`, and the CLI asks (or reads `KOAN_CODE`). |
| Subsonic `p=` | Refused with error 45. A Subsonic client signs in with an API key or an app password instead. |
| API keys, app passwords, invites, pairing, refresh tokens, OAuth | Unchanged: each already proves possession of something handed out. OAuth signs in through the web UI, so it asks there. |

### Authenticator apps

Any app that implements TOTP (RFC 6238), such as 1Password, Google Authenticator or Aegis: HMAC-SHA-1, six digits, a 30-second step, which every app accepts. The Account page shows the secret as an `otpauth://` QR code and as base32 to type, and turns it on once a code from the app is entered. A code is accepted one step either side of now, for a clock that drifts, and a step already used is refused, as RFC 6238 §5.2 requires, so a code read over someone's shoulder cannot be used again.

### Passkeys and security keys

WebAuthn (W3C Level 3): a passkey kept by a phone, a computer or a password manager, or a hardware key such as a YubiKey. The authenticator chooses the key's algorithm from those the server lists: ML-DSA-65, ML-DSA-87 and ML-DSA-44 first, which are post-quantum, then ES256, EdDSA and RS256, which nearly every authenticator still uses. A key keeps the algorithm it was made with, so one registered before its authenticator learned ML-DSA is replaced by removing it and adding it again; until then the account is no stronger than the older key. Attestation is not asked for, since the account's owner chooses the authenticator, and a key that comes with its maker's is refused. Browsers allow WebAuthn only on HTTPS and `localhost`, and scope a key to the server's host, so the server offers keys only when `server.url` is such an address, and they work only on pages served from it.

A passkey signs in on its own. The sign-in page asks the browser for one as it loads, and the browser offers the account's passkeys among the username field's suggestions where it can, or behind **Sign in with a passkey**. That sign-in requires the authenticator to verify the person, by biometrics or PIN, so the passkey stands for both factors: the device, and whoever unlocked it. A key that cannot verify the person is the second step after the password instead. A key's signature counter that goes backwards, as a cloned key's would, is refused.

### Recovery codes

Turning two-step sign-in on makes ten recovery codes, shown once: keep them in a password manager or on paper, apart from the phone and keys. Each signs in once in place of a code, wherever a code is asked for. The Account page counts those left, and **Make new codes** replaces the set. Only their SHA-256 is kept.

### Turning it off, and a lost device

Removing the last app or key turns two-step sign-in off, drops the recovery codes and ends the account's sessions. Someone who has lost their app, keys and codes asks an admin, who turns it off on the Users page (**Two-step off**), or at the server:

```bash
koan auth reset-password alice --remove-second-factor
```

Either ends the account's browser sessions. The demo server's shared account cannot turn it on, since a visitor would lock everyone else out.

### Limits

A code is checked only after the password has passed. Each username gets five wrong codes a minute, from every network, the account's own included: whoever is guessing already has the password. Wrong codes count against the account's password budget too. A sign-in waiting on its second step lasts five minutes and five wrong answers, after which the password is asked again.

A per-minute budget alone would let someone with the password guess for ever, so wrong codes and keys are also counted in a row, per account, in the database. After 100 (NIST SP 800-63B §5.2.2's ceiling, against which a guesser's odds are about one in 3,000), codes and keys are refused until the owner signs in with a passkey, which clears the count, or an admin turns two-step sign-in off. A right answer before then clears it too.

## Sharing devices between accounts

An account's devices are its own. To let someone with another account on the
server control one, share it from the device: see
[What another device may do](devices.md#what-another-device-may-do).
The grant names the device, its owner and the other account. The server relays
the playback set for it (play, the queue, the output, the preset, the volume,
hand-off) as the other account's request, never with the owner's powers, so
nothing of the owner's library, settings, favourites, playlists or history is
reachable. Any signed-in account sees the server's usernames when sharing.
Stopping the share removes the grant, and so does revoking the device's last API
key in the owner's account. Deleting an account removes every grant it made or was
made, with all else the server keeps of its devices, so a later account of the same
name has none of it.

## Token lifecycle

- **Access token**: 15 minutes. Sent as `Authorization: Bearer <token>`; see [GraphQL](#graphql) for the other ways in.
- **Refresh token**: 30 days. Single-use rotation (each refresh returns a new pair). Stored server-side for revocation.
- **Refresh**: `POST /auth/refresh` with `{"refresh_token": "..."}` returns new access + refresh tokens.
- **Logout**: `POST /auth/logout` with `{"refresh_token": "..."}` revokes the token.

## How credentials are kept

Accounts and sign-in are the `koan-auth` crate's. A copy of the database alone signs nobody in.

| Credential | Stored as | Why |
|---|---|---|
| Password | argon2id (19 MiB, 2 passes, 1 lane, random salt) | The parameters are OWASP's recommended minimum for argon2id, which RFC 9106 specifies. A slow, memory-hard hash makes each guess against a stolen database expensive. |
| Session and refresh token | SHA-256 of 256 random bits | A secret that long cannot be guessed, so a fast hash is enough. |
| API key | SHA-256 of 256 random bits | As above. A key is looked up by its digest, whose timing says nothing that helps find a key. |
| App password | ChaCha20-Poly1305, under a key derived (HKDF-SHA256) from the [server's secret](#the-servers-keys), bound to its account | Subsonic's token sign-in needs the plaintext, so it cannot be hashed. A copy of the database without the key does not open it. |
| Authenticator app secret | As an app password, under a key of its own | Checking a code needs the secret. |
| Passkey or security key | Its public key and signature counter | Nothing secret is held: a key proves itself by signing. |
| Recovery code | SHA-256 of about 74 random bits | Random and used once, so a fast hash is enough. |
| Access, invite and OAuth client tokens | Not stored: JWTs with an HMAC-SHA-256 (HS256), and no other algorithm accepted | Only the server that made a token checks it, so nobody needs a public key. Each of the three kinds has a key of its own, derived from the server's secret, so one is never taken for another. A token never grants more than the account has now, because the account's role is read again on every request. |

Changing an account's password ends every session, API key and app password it has, and makes every invite sent for it useless. A role change, a revocation or a deletion also closes the sockets the account holds open, so a connection keeps no more than its credentials now give it.

Signing in is guarded against guessing and against timing:

- An unknown username is checked against a dummy argon2 hash, so the response time does not reveal which usernames exist. The setup code and the introspection key are compared in constant time.
- Each address (or IPv6 /64) gets ten sign-in attempts a minute. Each username gets sixty failures a minute from all addresses together, except from networks the account has recently signed in from, so a stranger cannot lock its owner out. Only a few argon2 checks run at once, and a request that finds them all busy is refused rather than queued.
- Behind a reverse proxy, the client's address is the last `X-Forwarded-For` entry. The header is believed only from a proxy the server trusts, and if that entry is not an address, the request counts as coming from an unknown address, never from one the client wrote.
- Sign-in forms refuse cross-site posts (`Sec-Fetch-Site`, `Origin`), and an address to return to after signing in must be a path on this server.

Passwords follow NIST SP 800-63B: at least eight characters, no composition rules, and no forced expiry. Generated passwords carry about 116 bits. OAuth follows OAuth 2.1, with PKCE (S256 only), RFC 8414 metadata, RFC 7591 registration, RFC 9728 resource metadata and the RFC 9207 `iss` parameter; a code works once and expires after a minute. Pairing follows the shape of the device authorization grant in RFC 8628. [Two-step sign-in](#two-step-sign-in) follows RFC 6238 for codes and WebAuthn for passkeys and security keys, which with the password brings password sign-in to NIST SP 800-63B AAL2.

## Post-quantum cryptography

A large enough quantum computer would break the public-key cryptography in common use: RSA, ECDSA, Ed25519 and X25519. NIST [disallows](https://csrc.nist.gov/projects/crypto-transitions) curves the size of Ed25519 and P-256 after 2027. Ciphers, hashes and MACs with 256-bit keys are not expected to need replacing ([NIST IR 8547](https://csrc.nist.gov/pubs/ir/8547/final), §2.1.3). Where kōan chooses the cryptography, none of it rests on the first kind alone:

| What | Cryptography | Post-quantum |
|---|---|---|
| Access, invite and OAuth client tokens | HMAC-SHA-256 | Yes |
| Passwords, sessions, API keys, recovery codes, app passwords, authenticator apps | argon2id, SHA-256, ChaCha20-Poly1305, HMAC | Yes |
| [Devices on the local network](devices.md#what-another-device-may-do) | TLS 1.3 with X25519MLKEM768 and ML-DSA-65 device keys. Versions up to 0.90.0 are not encrypted | Yes |
| Passkeys and security keys | The authenticator's choice; ML-DSA is asked for first | Only those made with ML-DSA |
| HTTPS to a server | X25519MLKEM768 where the other end has it, else X25519 or P-256 | The key exchange, where both ends have it. Not the certificate: a post-quantum kind for public websites is [still being settled](https://www.chromium.org/Home/chromium-security/post-quantum-auth-roadmap/) between browsers and authorities |
| Controlling an Apple TV | Apple's Companion protocol: SRP, X25519 and Ed25519 | No: Apple's to change |
| Push notifications, app updates | ES256 for Apple's push service; Apple's and Google's code signing | No: theirs to change |

A kōan server does not do TLS itself, so whether a browser's connection has a post-quantum key exchange is up to the reverse proxy or tunnel in front of it. Anything sent without one could be recorded now and read later, passwords included. Signatures have no such risk, since they are checked as they are made.

### Upgrading from Ed25519

Servers up to 0.89.1 signed tokens with an Ed25519 key, and devices up to then proved themselves with one. A newer server makes itself a new secret when it starts and refuses every token signed before. Nothing accepts both, so there is no window in which the old key is worth stealing.

Before updating, back up the database and the whole `auth` directory together. Back them up again once the new server has started, since that is when it makes [`server.key`](#the-servers-keys), and leave `ed25519.pem` where it is while you may want to go back.

- **Apps, scripts and browsers stay signed in.** Passwords, API keys, app passwords, authenticator apps and passkeys are unaffected, and a browser or the terminal swaps its refresh token for a new access token.
- **MCP clients have to be connected again**, once each. Their registration was a token of the old kind. Remove the connection in the client and add it back.
- **Invite links and QR codes made before stop working.** Send new ones.
- **Your devices do not recognise each other on the local network** until the server and both apps are updated past 0.90.0. They still control each other through the server, and not at all where it is out of reach. Update the server first: an app gives itself a new key the first time it starts, and a server up to 0.89.1 does not take it.

Going back to an older version works while `ed25519.pem` is there. MCP clients are connected once more, and invites sent from the newer version stop working. A passkey made with ML-DSA cannot sign in on a version that does not know it. A server first set up on a newer version, or given new keys on one, has no such file, and an older one makes it: app passwords and authenticator apps do not work there, and do again on the newer version.

What is made while the older version runs is sealed under its `ed25519.pem`. When that is the file the server had before, it carries on working after upgrading again. When the older version made the file, or `koan auth regenerate-keys` was run there, **app passwords and authenticator apps set up on the older version stop working on the newer one**, which names their accounts in its log each time it starts:

- **App passwords:** revoke each one and make it again.
- **Authenticator apps:** an admin turns two-step sign-in off for the account on the Users page, or with `koan auth reset-password <name> --remove-second-factor`, and it is set up again. A recovery code, a passkey or a security key still signs the account in.

## GraphQL

Every request to `/graphql` and `/graphql/ws` carries one credential, checked in this order:

1. **The web UI's session**, the `koan_access` cookie, which a browser signed in to the web UI sends by itself.
2. **`Authorization: Bearer <credential>`**, either an access token from `/auth/login` or an API key. A token suits a client that signs in with a password and refreshes; a key suits a script or a device, since it does not expire and is revoked on its own, without touching the account's password or other sessions.
3. **`?token=` on `/graphql/ws`**, for WebSocket clients that cannot set a header. It is refused on `/graphql`.

The request acts as the account the credential names, at that account's role as it stands now, so a role change or a deletion applies to the next request rather than when a token expires. A credential that is missing or no longer good gets `401` with `WWW-Authenticate: Bearer`. A subscription socket is authenticated as it opens and closed when its account changes or, for a token, when the token expires; the client reconnects and authenticates again (see [Sockets](#sockets)).

Tokens scoped to MCP through OAuth are refused here. With `[graphql] auth_enabled = false`, every request is an anonymous admin; that suits a server reachable only from the machine it runs on.

```bash
# A key for a script: printed once
koan auth api-key create --username alice --name scripts

curl -s https://koan.example/graphql \
  -H "Authorization: Bearer $KOAN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"query": "{ nowPlaying { state } }"}'
```

## OAuth, for MCP clients

With `server.url` set, the server is an OAuth 2.1 authorization server for its own `/mcp`: discovery at `/.well-known/oauth-protected-resource/mcp` and `/.well-known/oauth-authorization-server`, open registration at `/oauth/register`, consent at `/oauth/authorize` behind the web UI's sign-in, and `/oauth/token` (authorization code with PKCE S256, and refresh).

What it issues are kōan access and refresh tokens scoped to MCP (`"scope": "mcp"` in the JWT): `/mcp` accepts only those, and GraphQL and the web UI refuse them, so a connection cannot do more through GraphQL than MCP allows it. The account is looked up on every request, as for any session.

Two things differ from an app's session. A client id is a JWT only the server can make, carrying the client's redirect URIs, so registrations need no storage and new keys send every client back to register. And each connection's refresh tokens are one grant: a spent refresh token presented again more than 30 seconds later, or a code exchanged twice, means a copy is in other hands, and revokes the whole grant. App and browser sessions are exempt, since tabs and tasks sharing one session may race a refresh.

`/oauth/register` allows 10 registrations per IP per hour and `/oauth/token` 60 requests per IP per minute.

## GraphQL Playground

```bash
KOAN_SERVER__URL=http://localhost:4000 koan --headless --playground
# Prints: GraphiQL: http://127.0.0.1:4000/graphql?introspection-key=<uuid>
# Auto-opens the browser. The introspection key is injected into all requests.
# Key is process-scoped — dies when the server exits.
```

The playground page only renders with the correct `?introspection-key=` param (403 otherwise). The key is injected as an `X-Introspection-Key` header on every GraphQL request. Normal JWT auth still works for real API clients.

The key is not checked against any account: a request carrying it is served as an admin, with no token. That is fine on a machine of your own and not on a server others can reach, since anyone who reads its log, where the URL is printed, has admin access until it restarts. Leave `--playground` off a deployed server. To explore one, point a GraphQL client (Altair, Insomnia, Bruno) at its `/graphql` with an API key or an access token as `Authorization: Bearer <credential>` (see [GraphQL](#graphql)). A key does not expire, which suits a client left open.

## 1Password integration

With the `op` CLI installed, creating a user or resetting a password at a terminal offers to generate a 32-character password and to save it to 1Password as `koan@hostname`, asking again before updating an existing item. `--save-to-1password` saves without asking, and is the only way it happens without a terminal.

## The server's keys

The server's secrets are made when it first starts, or by `koan auth setup`:
```
~/.config/koan/auth/server.key   # two secrets and a checksum (0600 perms)
~/.config/koan/auth/.gitignore   # wildcard * — prevents commits
```

Whoever has the file can sign in as anyone. Tokens are made and checked with keys derived from the first secret, and the app passwords and authenticator app secrets in the database are sealed under keys derived from the second.

**Back it up with the database, and never delete it.** It may be the only copy of what the app passwords and authenticator apps were sealed under. A server with sign-in on does not start, and says why, when:

| What it says | What to do |
|---|---|
| `server.key` is damaged | Restore it from a backup. |
| `server.key` is missing, and the database holds app passwords or authenticator apps | Restore it from the backup the database came from. When nothing is sealed, the server makes new keys and carries on. |
| `server.key` is not the one this database was sealed under | Put back the one that was. The two were restored from different backups, or one was copied from another server. |

Without a backup, [make new keys](#a-server-key-that-is-lost-or-in-other-hands): the accounts stay, and the app passwords and authenticator apps are set up again.

A server that does start names in its log the accounts with an app password or authenticator app that does not open under its key, which is how one [set up on an older version](#upgrading-from-ed25519) can end up.

### What is in it

Three lines of text, each ended by a line feed, with nothing before, between or after them:

```
tokens <64 hex digits: 32 random bytes>
sealing <64 hex digits: 32 random bytes; more on a server set up on 0.89.1 or earlier, whose secret is every byte of its ed25519.pem>
sha256 <64 hex digits: the SHA-256 of the two lines above, line feeds included>
```

The hex is lowercase. The checksum finds accidental damage; it does not stop someone who can write the file. The database keeps a check on the second secret, in the one row of `koan_auth_sealing`: 32 bytes of HKDF-SHA256 (RFC 5869) with the secret as the input key, `koan` as the salt and `sealing key check v1` as the info, in lowercase hex. It does not reveal the secret, and a backup tool can work it out to see that a key and a database belong together. A database has no such row until a server of this version has started on it, or while new keys are being made.

### Coming from 0.89.1 or earlier

Such a server has `ed25519.pem` in the same directory. Its app passwords and authenticator app secrets were sealed under that file, so the server copies it into `server.key` as the second secret the first time it starts on a newer version. After that it serves an older version, or to make `server.key` again if that is lost, and it can be deleted once there is no going back and `server.key` is in a backup.

## Recovery / lockout

### A forgotten admin password

Another admin can reset it from the web UI's Users page. When there is no other admin, reset it from a shell on the server, run against the config directory the server uses. The server can stay running; the new password works at the next sign-in.

| Where the server runs | Run |
|---|---|
| Directly on a machine | `koan auth reset-password admin` |
| `docker run` | `docker exec -it koan koan auth reset-password admin` |
| Docker Compose | `docker compose exec koan koan auth reset-password admin` |
| Kubernetes | `kubectl -n koan exec -it deploy/koan -- koan auth reset-password admin` |

It asks for the new password, or offers to generate one and prints it once. Without a terminal, pass it in the environment:

```bash
kubectl -n koan exec deploy/koan -- env KOAN_PASSWORD='…' koan auth reset-password admin
```

`koan auth list-users`, run the same way, shows the usernames and roles when the admin's name is forgotten too. A reset signs the account out everywhere: it ends its sessions and revokes its API keys and app passwords, so its apps and scripts need signing in again. Its devices are no longer shared with other accounts, and an Apple TV of its that was [set up to be woken](apple-tv.md#playing-to-it-while-it-sleeps) has to be set up again by somebody at the TV, with the code it shows.

An admin who has also lost their [two-step sign-in](#two-step-sign-in) adds `--remove-second-factor`, which turns it off so the new password alone signs in.

### A server key that is lost, or in other hands

```bash
koan auth regenerate-keys
```

This replaces `server.key` and removes `ed25519.pem` where there is one, naming it if it cannot. A running server has the new keys from its next request. If it is interrupted, run it again; until then the server starts on the keys it had, if they were sound, or on the new ones.

- **Deleted:** every app password.
- **Turned off:** every authenticator app. The command names the accounts; one with no passkey or security key besides is signed out, and signs in with its password alone until it sets up two-step sign-in again.
- **Refused:** invites already sent, and MCP clients, which are connected again.
- **Unaffected:** passwords, passkeys, security keys, API keys and other sessions. Someone who had the key may have signed in with it, so look over each account's sessions and API keys, and reset passwords where in doubt.

A container whose server does not start has nothing to run the command in, so give it one of its own on the same volume (on Kubernetes, a pod that mounts the state volume):

```bash
docker compose run --rm --entrypoint koan koan auth regenerate-keys
```

### Turning sign-in off

```toml
# config.toml
[graphql]
auth_enabled = false
```

> **Warning:** with auth disabled, anything that can reach the port is an admin — it can read your
> entire library, control playback and rewrite config. The `Origin` and `Host` checks keep a web page
> you visit from being that "anything", but they are not a substitute for auth: any other machine on
> the network still gets in. Only disable auth on a host you control, bound to `127.0.0.1`, and never
> with the port forwarded.

### Starting again

```bash
koan auth reset
# Deletes all keys, users, and tokens. Prompts for confirmation.
# Then: koan auth setup
```

Restart a server that was running, before anyone sets up an app password or two-step sign-in: until `koan auth setup` has made new keys or it is restarted, it holds the old ones, and nothing sealed under those opens afterwards.

## Configuration

```toml
# config.toml
[graphql]
enabled = false           # default: false — true serves the API with the TUI
auth_enabled = true       # default: true
access_token_ttl = "15m"  # access token lifetime
refresh_token_ttl = "30d" # refresh token lifetime
```

## In-process access

The TUI runs in the same process as the player and bypasses auth entirely. `koan mcp` does too, but executes at `user` role rather than admin — its transport carries no credential, so anything it can reach is reachable by whoever can talk to the MCP process. A server's `/mcp` acts as the signed-in account, with an admin account capped the same way. That leaves out the mutations that move files (`organize*`), rewrite config, trigger scans, or change the output device. Set `KOAN_MCP_ADMIN=1` to opt back in.

Auth otherwise applies to HTTP API clients (GraphQL, web UI). The web UI can also take the account from an authenticating reverse proxy; see [Behind an authenticating proxy](headless-server.md#behind-an-authenticating-proxy). The Subsonic REST API is separate — see below.

## Cookies

`/auth/login` sets two `HttpOnly` cookies: `koan_access` (the JWT, `Path=/`) and `koan_refresh` (`Path=/auth`, so it is never attached to an API call). Both are `SameSite=Lax`, which is what keeps them off cross-site requests — a foreign page cannot use them to open a WebSocket or fire a mutation.

The refresh token is also returned in the login response body, because the CLI and other non-browser clients have no cookie jar and keep it in `config.local.toml`. `/auth/refresh` takes the token from the request body only and answers with new tokens, so it is no use to script in a page: the web UI renews through `/auth/renew`, which reads the cookie and answers with cookies alone.

Refresh tokens are stored in the database as `sha256(token)`, so a database read yields nothing usable.

## Sockets

A socket is authenticated once, when it opens, so `/graphql/ws` and an app's link at `/rest/koanLink` close whenever something about their account changes that can narrow what it may do: its role, its password, its deletion, a key or app password revoked, or a device's key replaced when it signs in again.

Signing out does not: no socket rests on a refresh token, so the account's other devices stay connected. A subscription socket also closes when the token it opened with expires. The client reconnects and is authenticated as things then stand. A change made by another process, such as `koan auth` at a terminal while the server runs, reaches sockets when they next reconnect.

## Subsonic API

`/rest/*` is kōan's Subsonic REST API, with the OpenSubsonic extensions `apiKeyAuthentication`, `formPost` and `songLyrics` (listed, without sign-in, by `getOpenSubsonicExtensions`), and koan's own. Clients sign in with one of:

- **API key** (`apiKey=`) — preferred. A key acts as the account that made it, at that account's current role, until revoked; it is sent without `u`, and sending it with `u` or any other credential is error 43. Keys are 32 random bytes and only `sha256(key)` is stored, so a key is shown once, when it is made.
- **Account password** (`p=`, plain or `enc:` hex) — checked against the account's argon2 hash; a successful check is remembered for ten minutes. An account with two-step sign-in is refused (error 45): Subsonic has nowhere to carry a second factor. argon2 is expensive by design, so at most one check per core (2 to 8) runs at once and a request arriving when all are busy gets error 0, "server busy", rather than waiting. The protocol sends the password with every request, so use it only over HTTPS.
- **App password** (`u` + `t` + `s`, or `p=`) — for clients that only sign in with Subsonic token auth. Made per app on the web UI's Account page or in the apps under Settings → Account → App passwords, shown once, and usable until revoked; changing the account's password revokes them all.
- **Shared secret** (`u` + `t` + `s`, or `p=`) — the optional `[subsonic]` secret and its username, acting as `user`, for clients that have no account.

Which credential a client should use:

| Client | Credential |
| --- | --- |
| The web UI | The account's password |
| kōan's apps, and Subsonic clients that support OpenSubsonic API keys | An API key (kōan's apps get one from an invite, pairing, or by signing in with the password once) |
| Subsonic clients that sign in with a token (`t`/`s`) | An app password |
| Older clients that send the password itself (`p=`) | The account's password over HTTPS, or an app password |

### Sign-in limits

Every request carries its credential, so failed password sign-ins are limited three ways: per address and username (10 a minute), per address (30), and per username from every address together (60). The last is shared with `/auth/login` and the web UI's sign-in, so spreading guesses across addresses or doors gains nothing.

Since anyone can spend that budget, it does not apply to a network the account signed in from in the last week, by password or by a browser refreshing its session: an outsider cannot lock the account's own people out. Only failures count, so a client syncing a library is never slowed.

API keys and the shared secret's token are random and not worth guessing, so they are never limited, and a flood of wrong passwords for an account cannot lock out the apps signed in with either. An IPv6 address counts as its /64.

Subsonic token auth (`t = md5(password + salt)`) cannot be checked against the account's own password, because the server keeps only its argon2 hash; a password the server can read back is one its admins and anyone with the database can read too. App passwords are the exception made for token-only clients.

Each is random, never the account's password, and stored sealed with ChaCha20-Poly1305 under a key derived (HKDF) from the [server's secret](#the-servers-keys) and bound to its account, so a copy of the database alone does not yield them, and making new keys retires them.

An account without app passwords gets error 41 for a token, which tells a client to fall back to a password or a key. Token auth still protects little in transit — a captured token replays — so use HTTPS.

```bash
koan auth api-key create --username alice --name phone   # prints the key once
koan auth api-key list [--username alice]
koan auth api-key revoke 3

koan subsonic setup           # generate the shared secret, enable /rest/*
koan subsonic status
koan subsonic disable
```

Signed-in users manage their own keys in the web UI under **API keys**, and in
the apps under Settings → Account → API keys, where the server lists the
`koanApiKeys` extension (`/rest/koanApiKeys`, and `koanCreateApiKey` and
`koanRevokeApiKey` by POST), signed with an API key or the account's own password: an app password cannot make or revoke keys, so one that leaks cannot outlive its revocation. Both list each key's name, when it was made and
when it was last used, never the key itself. A new key is shown once. Each
device signed in to kōan has a key of its own, so revoking one is how a lost
phone is cut off. The server then forgets the device too, unless another key is
its as well: its push token, its Apple TV pairing and what was waiting for it go
with it, and it can be [shared](devices.md) with the account it left. The apps mark their own key and leave revoking it to
**Sign Out**.

App passwords are managed the same way, where the server lists the
`koanAppPasswords` extension: `/rest/koanAppPasswords` lists the account's own,
and `koanCreateAppPassword` (with `name`) and `koanRevokeAppPassword` (with
`id`) make and revoke one by POST. They take the same sign-ins as API keys, so
an app password cannot list, make or revoke app passwords, its own included.
An account sees and revokes only its own. The server lists the extension only
when it has the key app passwords are sealed under; the apps show the
section only on a server that lists it, and not while offline.

A koan app that joined by invite keeps its key as `remote.api_key` in `config.local.toml`, and signs in with it ahead of any password, `KOAN_REMOTE__PASSWORD` included. Sign out to go back to a password. `readonly` accounts, and their keys, get error 50 from every endpoint that writes.

