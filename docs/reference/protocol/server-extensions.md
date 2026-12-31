# Server extensions

kōan's server speaks Subsonic, and adds what Subsonic has no way to say: a server reaching a client, devices commanding each other, signing in without typing a password into every device, and per-account state such as play history and EQ that every device shares. Each addition is listed as an OpenSubsonic extension in `getOpenSubsonicExtensions`, and a client decides what to offer from that list rather than from the server calling itself kōan. A kōan server older than an extension does not list it, and a server that is not kōan may list one.

This page specifies each extension: what it is for, its endpoints, and who may call them. The link's messages are on [Link](link-protocol.md). kōan's own clients implement the client side in `koan_core::remote`.

## Conventions

Unless an endpoint says otherwise:

- Every endpoint is under `/rest/` and authenticates like any other Subsonic call: `u` with `p` or `t`+`s`, or `apiKey`. `f=json` returns JSON, otherwise XML, inside the usual `subsonic-response` envelope.
- Parameters may be sent in the query string or, under OpenSubsonic's `formPost`, in an `application/x-www-form-urlencoded` POST body (except a `koanDspFile` upload, whose body is the file). Endpoints marked **POST** accept only POST; secrets they take belong in the body, where proxies do not log them.
- Times are milliseconds since the Unix epoch, except where an attribute is an ISO 8601 string.
- Track ids are the server's track uids, the ids `getSong` and the rest publish.
- An answer with no element named is an empty `ok` response.

Credentials differ in what they may do. An account's **own password** and its **API keys** may manage the account's credentials and its EQ. An **app password** is a credential handed to one third-party app, and the server's **shared secret** (`[subsonic]`) belongs to no account; neither may make keys, approve pairings or reach EQ. See [Authentication](../../guide/authentication.md).

## The server's address

`ping` from a kōan server with `server.url` set carries `serverUrl`, the address it is reached at, beside OpenSubsonic's `type` and `serverVersion`. A client keeps it while signed in and identifies the server by it, as the `library` it announces on the local network, so devices that reach one server at different addresses agree that it is the same one. A server without it, or one that is not kōan, sends none, and the client falls back to the address it signed in with.

## Sign-in and accounts

### `koanSignIn`

Trades the account's password for an API key, so a device sends the password once and keeps a key of its own.

`GET|POST /rest/koanSignIn?name=<device>&device=<id>`, signed with the account's own password (`p=enc:…` works over plain HTTP). Answers `join` with `username` and `apiKey`. The key replaces any of the account's keys with the same `name`, so a device that signs in again holds one key. `device` is the id it links with: a different device whose key is replaced for having the same name is signed out and [forgotten](#koaninvite). Any other credential is refused with error 50.

An account with two-step sign-in also needs `code`: a code from its authenticator app, or a recovery code. Without one, or with a wrong one, the answer is error 45, koan's own code for "a second factor is needed", whose message says which; the client asks the person for a code and signs in again. A server that predates two-step sign-in ignores `code`. Error 45 answers the account's password on every other request too, since nothing else takes a code.

### `koanInvite`

Invite links: an admin mints a signed token for an account, or any account for itself, and a device trades it for an API key without the password. The token, the link format and redeeming it are on [Pairing and invites](pairing-and-invites.md#invites-koaninvite).

| Endpoint | Caller | Parameters | Answer |
|----------|--------|------------|--------|
| `koanJoin` | none: the token is the credential | `invite`, `name` | `join` with `username`, `apiKey` |
| `koanInvite` | any account for its own `username`; an admin for any, and for `reset` | `username`, `reset=true` to set a new random password and disconnect the account's links | `invite` with `username`, `token`, `qrToken`, and `password` when reset |
| `koanCreateUser` | admin | `username`, `role` (`admin`, `user`, `readonly`) | `invite` with `username`, `token`, `qrToken`, `password` |
| `koanUsers` | admin | | `users`, one `user` per account with `username`, `role` |
| `koanSetUserRole` | admin | `username`, `role` | empty |
| `koanDeleteUser` | admin | `username`; not the caller's own | empty; the account's links are disconnected |
| `koanRevokeKey` | API key | `device`, the id of a device leaving the account | empty; revokes the key the request is signed with |

These are not listed as extensions of their own and are present wherever `koanInvite` is. The admin endpoints, and `koanInvite` for oneself, need the account's own password or API key. `koanRevokeKey` is how an app gives up a key it has replaced, such as the one a join superseded, or was given by an account it is leaving. Leaving, it sends `device`.

A device is forgotten when the last API key naming it is revoked, whichever way that happens: here with `device`, `koanRevokeApiKey`, a password change or reset, two-step sign-in turned on, the web UI, the command line, or the account deleted. Its record, push handle, Live Activity, Apple TV pairing and waiting commands go, as a `forget` report has them, with the shares the account made of it, and the account's other devices are sent `forgotten` when they next link. `koanRevokeKey` without `device` forgets nothing, since the device has another key that it may not have linked with yet. An app also leaves `device` out when it signs in under the same username at another address, which may be the same account.

### `koanPasswords`

`POST /rest/koanSetUserPassword` with `password`, and `username` (default: the caller). An admin may set any account's password; anyone else only their own, and must give the current one as `current`. A wrong `current` counts against the account's sign-in limit and answers error 0, not 40, so an app does not read it as its own sign-in failing.

Every session, key, app password and link of the account ends. Changing one's own password answers `join` with a new API key named `name`, since the key the request came with was among those revoked; setting another account's answers empty. The device that key was registered for is the one device not forgotten. Signed with an API key or the account's own password.

### `koanApiKeys`

The account's own API keys. Signed with an API key or the account's own password.

| Endpoint | Parameters | Answer |
|----------|------------|--------|
| `koanApiKeys` | | `apiKeys`, one `apiKey` per key with `id`, `name`, `created`, `lastUsed` (ISO 8601), and `current` for the key signing this request. Never the key itself |
| `koanCreateApiKey` (**POST**) | `name` | `apiKey` with `id`, `name`, `key`. The key is shown once |
| `koanRevokeApiKey` (**POST**) | `id` | empty. Refuses the key signing the request: that is signing out. The key's device is [forgotten](#koaninvite) unless another key names it |

### `koanAppPasswords`

The account's app passwords, for Subsonic apps that sign in only with a `t`/`s` token. Listed only when the server has the key app passwords are sealed under. Signed with an API key or the account's own password.

| Endpoint | Parameters | Answer |
|----------|------------|--------|
| `koanAppPasswords` | | `appPasswords`, one `appPassword` per password with `id`, `name`, `created`, `lastUsed` (ISO 8601). Never the password |
| `koanCreateAppPassword` (**POST**) | `name` | `appPassword` with `id`, `name`, `password`. Shown once; error 0 when the account holds as many as it may |
| `koanRevokeAppPassword` (**POST**) | `id` | empty |

### `koanPair`

Signing in a device with no keyboard: the device waits on a WebSocket at `/rest/koanPair` while someone signed in approves it with `koanPairInfo` and `koanPairApprove`. Specified on [Pairing and invites](pairing-and-invites.md#pairing-koanpair).

### `koanMcp`

`/rest/koanMcp` answers `mcp` with `url` (the server's `/mcp` endpoint) and `connect` (the page explaining how to connect an assistant). Listed only when `server.url` is set, since MCP's OAuth sign-in needs the address the server is reached at. See [MCP integration](../../guide/mcp-integration.md).

## Devices

### `koanLink`

The standing WebSocket at `/rest/koanLink` through which the server commands a client and the client reports what it is playing. Specified on [Link](link-protocol.md).

### `koanDevices`

The account's devices sent down each link, commands relayed between them, handoff, Live Activity pushes, and `/rest/koanCommand` for a device whose link is down. See [Link: Devices](link-protocol.md#devices).

### `koanPush`

The server pushes to the iOS app through kōan's [push relay](push-relay.md): wakes it once iOS has suspended it, asks it to play, updates its Live Activities. Listed only where `[push]` is on. Where it is listed, the app asks to show notifications, registers with the relay and sends the relay's handles up the link (`push`, `activity`), and runs a tapped notification's command by sending its `claim`. Where it is not, the app asks for nothing and sends the server nothing.

### `koanAck`

Commands answered once acted on, relayed back to the sender, with `koanCommand` waiting for the answer. See [Link: Acks](link-protocol.md#acks).

### `koanShares`

Sharing a device with other accounts on the server. A device cannot be shared with an account that already has one under the same id. See [Link: Shares](link-protocol.md#shares).

### `koanDeviceKeys`

Devices proving to each other on the local network that they belong to the same account. A device that links with an API key and `deviceKey` registers its public key, kept on that key's row, so revoking the key drops it. Signing out ends nothing on the server by itself: a kōan app revokes the key it was given by signing in (`koanRevokeKey`) as it signs out or changes account, once and without waiting for the answer, and leaves one a person entered. The server then forgets the device. A key left standing keeps the device the account's own ([Shares](link-protocol.md#shares)). A key binds to the first device it registers. A key that has registered no device yet, as one made by signing in again, takes the device over, and the account's older keys for that device are revoked. Any link opened with a `deviceKey` parameter is sent `deviceKeys`, when it links and whenever the account's keys change, whether or not its key could be kept.

A public key belongs to one account. One that another account's API key has registered is refused, and nothing changes: the link stays open, and the device learns of it only by its key being absent from `deviceKeys`. A device whose key is absent makes itself a new keypair and links again, once each time the app runs. This is what lets a device move between accounts while its old API key still stands. It does not do so for a kōan server whose `version` is below 0.90, which can keep no ML-DSA key and offers this extension in the same words. Revoking the key that registered it frees the public key.

The refusal is made as a key is registered. A database in which two accounts registered one public key before the server refused it keeps both. A device is then told apart by its id as well as its key.

The key is in the address the link is opened at, so a device signed in to a server over plain HTTP shows it to the network before the server has it.

How the keys are used is on [Nearby](nearby-protocol.md#who-the-peer-is).

### `koanTvPairing`

The server keeps the account's Apple TV pairings and hands them to the account's devices, which wake the TVs with them. See [Link: Apple TV pairing](link-protocol.md#apple-tv-pairing).

## Account data

### `koanHistory`

The account's play history as the one record every device reads.

`/rest/koanHistory?since=<cursor>&count=<n>` (any role) answers `koanHistory` with `cursor`, `more`, a `play` per play after the cursor (`id`, `seq`, `played`, `listenedMs`) and a `forgotten` per play forgotten since (`played`, and `id` unless the track has left the library). `count` defaults to 500 and is capped at 1000; omit `since` to start from the beginning. Page until `more` is false and keep the last `cursor`.

`/rest/koanForgetPlays` (role `user`) forgets plays for every device: repeated `id` with a matching `time` (when each play started, as `scrobble` takes it), or `through=<time>` for every play up to then.

Plays are recorded with `scrobble`. When the history moves, each linked device is sent `historyChanged`. See [Play history](../../guide/remote-servers.md#play-history).

### `koanScrobbling`

The account's forwarding to ListenBrainz and Last.fm, set up from an app. Refused for the shared secret, which has no plays of its own.

| Endpoint | Parameters | Answer |
|----------|------------|--------|
| `koanScrobbling` | | `koanScrobbling`, one `service` per connected service with `name` (`listenbrainz`, `lastfm`), `account`, `connected` (when, in ms), `pending` (plays waiting), and `error` when the service stopped accepting the token |
| `koanScrobblingConnect` (**POST**) | `token`, in the body only | as `koanScrobbling`. The token is checked with ListenBrainz first |
| `koanScrobblingDisconnect` | `service` (`listenbrainz` by default, or `lastfm`) | as `koanScrobbling`; plays waiting are dropped |

The token is never sent back. Last.fm is connected through the web UI, which needs a browser round trip. See [Scrobbling](../../guide/headless-server.md#scrobbling).

### `koanMetamuse`

The [metamuse](../configuration.md#metamuse) service the server looks artists and albums up at, set from an app and asked on behalf of every device.

| Endpoint | Parameters | Answer |
|----------|------------|--------|
| `koanMetamuse` | | `koanMetamuse` with `connected`, `mayChange`, and to an admin `url`, how many `pictures` of artists the server keeps, and their `pictureBytes` |
| `koanMetamuseConnect` (**POST**, admins) | `url` and `key`, in the body only | as `koanMetamuse`. The address and key are tried first |
| `koanMetamuseDisconnect` (**POST**, admins) | | as `koanMetamuse` |
| `koanMetamuseArtist` | `mbid`, or `name` with up to three `album` titles | as `getArtistInfo2`, for an artist the server need not hold. `musicBrainzId` is who the name was taken for, `largeImageUrl` is the photograph at its source, and `koanImage` is false. Empty, with `koanAsked` false, where the server has no metamuse, and error `46` while it is still looking and has nothing yet |
| `koanMetamuseAlbum` | `releaseGroup`, `mbid` (a release's), or `artist` and `title` | as `getAlbumInfo2`, for an album the server need not hold. Only on a server that also lists `koanAlbumInfo`. An error where the server has no metamuse, or it is still looking |

The key is never sent back. Changing it takes an account's password or an API key, not an app password.

### `koanGathered`

What the server's metamuse has gathered about any artist or album: the biography or description, a photograph to head an artist's page, reviews, pictures and controversies. The server need not hold the artist or album. For those it does, use [`koanGatheredFeed`](#koangatheredfeed), which it answers from what it keeps.

`/rest/koanGathered` takes an artist as `koanMetamuseArtist` does, or with `of=album` an album as `koanMetamuseAlbum` does. It waits a few seconds for sources that have not answered, and returns `koanGathered`:

| Field | Meaning |
|-------|---------|
| `complete` | `false` while sources have yet to answer: asking again brings the rest |
| `review` | `publication`, `url`, and where known `rating` as printed, `author`, `publishedAt` (ISO 8601, as precise as is known) and `excerpt` |
| `picture` | `url` (the original), `source`, and where known `thumbnailUrl`, `width` and `height` (the original's, or its proportions), `credit` and `licence`. Logos and banners are left out |
| `controversy` | `heading`, `text`, `source` and `url` |
| `text` | The biography, or the album's description: `text`, `source` and `url`. Absent where there is none |
| `portrait` | The photograph that heads an artist's page: `url` and `credit`. Absent where there is none |
| `certain` | With `complete`, whether every source could be asked and what is missing is known not to exist. A client then drops a `text` or `portrait` it holds and the answer lacks. Where it is `false` or absent, a client keeps what it has |

The lists are empty, `text` and `portrait` absent, and `complete` true, on a server with no metamuse. The addresses are the sources' own, so a client fetches a picture from where it is published.

### `koanGatheredFeed`

The server asks its metamuse about every artist and album in its library ahead of time and keeps the answers, so that a device can hold a copy and draw a page without waiting.

`/rest/koanGatheredChanges?since=<version>` (any role) answers `koanGatheredChanges`, a page of what was stored after a version, oldest first:

- `version`: where this page ends, to send as `since` next time. It is opaque, and absent while nothing is stored.
- `more`: whether another page follows.
- an `entry` per artist or album, with its `id`, its `kind` (`artist` or `album`) and the fields of [`koanGathered`](#koangathered). It replaces whatever was held for that id. An entry with nothing in it and `complete` true says that nothing was found.

Without `since`, or with one the server did not give or lost when its database was restored from a backup, the pages start from the beginning. A client that comes to read more of an entry than it did, as after an update, starts from the beginning too. Applying an entry again changes nothing, so a client keeps each page together with its `version` in one transaction and goes on from there. An artist or album that leaves the library is not named: a client drops what it holds for one that is gone from its own copy.

`/rest/koanGatheredOf?id=<id>` (any role) answers `koanGathered` for one of the server's artists or albums with what it holds, at once. Where `complete` is false the server asks for the rest ahead of everything else, for two minutes, and what it finds arrives as any other change. A client waiting for it asks again only if it has no link.

An app linked to the server is told when to ask: see [the link](link-protocol.md#what-is-gathered).

An unfinished answer is asked about again after 15 minutes, a finished one after a week, and either at once when the artist's or album's name or MusicBrainz id changes, or `refresh=true` looks it up again (`koanInfoRefresh`). Pictures are addresses at their sources, and are not kept by the server.

### `koanPlaylistOrder`

The order of the account's playlists, which Subsonic has no call for, kept on the server so every device lists them alike.

`getPlaylists` lists the account's playlists in that order. `/rest/koanPlaylistOrder` (role `user`) sets it from repeated `id`, the playlist ids in the order wanted, and answers empty. The client sends the whole list on every reorder, so two devices reordering at once settle on one list rather than a mix of both. The account's own playlists are ordered; another account's public playlist named in the list keeps the place its owner gave it. Ids the server does not know are skipped, and the account's playlists the list leaves out keep their places between those it names. Each change sends the account's links `sync`.

A client adopts the listing's order when it syncs playlists, leaving its playlists the server does not hold (local ones, ones not yet pushed) where they sit among the rest. A reorder made on the client before its last send succeeded is sent at the next sync instead of being replaced by the server's order. A server without the extension lists playlists in its own order, which clients do not adopt.

### `koanDspProfiles`

The account's EQ profiles kept on every device. Signed with the account's own password or an API key only.

| Endpoint | Parameters | Answer |
|----------|------------|--------|
| `koanDspProfiles` | `since` (revision; 0 for all) | `koanDspProfiles` with `cursor`, a `profile` per change after `since` (`uid`, `rev`, `editedAt`, and `doc`, absent for a deletion), and a `dismissed` per output whose AutoEQ suggestion was turned down (`output`) |
| `koanDspProfileSave` (**POST**) | `uid` (UUID), `editedAt`, `doc` (the profile's JSON) | `koanDspSaved` with `rev`, `stored`, and a `missing` (`sha256`) per file the profile names that the server lacks |
| `koanDspProfileDelete` (**POST**) | `uid`, `editedAt` | `koanDspSaved` |
| `koanDspFile` | `sha256` | the file's bytes |
| `koanDspFile` (**POST**) | `sha256` and the credentials in the query string; the raw bytes as the body, not form-encoded | empty |
| `koanDspDismiss` (**POST**) | `output` | empty |

The later edit wins: a save or delete whose `editedAt` is older than the stored copy's is not stored (`stored="false"`), and `editedAt` is capped at the server's clock so a device whose clock runs ahead cannot outrank later edits. After a stored save the client uploads each `missing` file; an upload must match its SHA-256 and the size the profile gives. The server caps the number of profiles and the total size of their files per account. Each stored change sends the account's links `dspProfilesChanged`. See [On every device](../../guide/dsp.md#on-every-device).

### `koanDspDeleted`

Profiles deleted in the last thirty days, which the server keeps. The same credentials as `koanDspProfiles`.

`koanDspDeleted` answers `koanDspDeleted` with a `profile` per deletion, newest first: `uid`, `name`, `deletedAt`, `expiresAt`. `koanDspRestore` (**POST**, `uid`) saves one again as an edit made now, which every device adopts, and answers `koanDspSaved`. A profile whose files never reached the server cannot be restored.

## Library

### `koanArtistInfo`

Artist biographies and photographs the server resolves for its whole library ahead of time, so a client draws an artist page without waiting, and every device sees the same answer.

The server asks its [metamuse](../configuration.md#metamuse) by the artist's MusicBrainz id, or by name with the titles of their records. It walks the artists with an id, their own or a release's, that it has not looked up, newest records first, after each scan and daily; what it found is looked up again after 30 days, and after 7 where it lacks the text or the photograph. An artist the walk has not reached is looked up when a client asks. A server with no metamuse looks nothing up.

`getArtistInfo2` (role `user`, Subsonic's `id`) answers `artistInfo2` with Subsonic's `biography` (plain text), `musicBrainzId`, and `smallImageUrl`, `mediumImageUrl` and `largeImageUrl`, each the photograph's address at its source, and koan's:

| Field | |
|-------|---|
| `koanBioUrl` | the page the biography is from |
| `koanImageCredit` | the photographer and licence, which the licence asks to be shown with it |
| `koanImage` | whether `koanArtistImage` has a photograph for the artist |
| `koanAsked` | `false` where the server has no metamuse, so that no `biography` says nothing of the artist |

An artist nothing was found for is an `artistInfo2` with `koanImage` false and no `biography`. So is every artist not already held, where the server has no metamuse. A lookup that failed (metamuse unreachable, with nothing held) is an error (`0`), so a client does not remember it as nothing found.

`/rest/koanArtistImage` (role `user`, `id`) answers the photograph as the server keeps it, an image type by its bytes, or not found (`70`) when the artist has none.

kōan's apps ask these for an artist synced from a server listing the extension, and keep the answer for a week, or for a day where it lacks the text or the photograph. Where the server cannot be reached, or does not list it, they resolve the artist themselves, and a device with a library of its own walks it as the server does. Other Subsonic clients read `getArtistInfo2` as Navidrome's, without koan's fields. Where the server's metamuse is the only one to be asked, error `46` means that it is still looking, and an app asks the server again rather than anybody else.

### `koanPictures`

The pictures [`koanGatheredFeed`](#koangatheredfeed) lists for an artist, from the server's own copies, so that a device asks none of the sites they are from.

`/rest/koanPicture`, for any signed-in account, answers an image, of the type its bytes say: usually WebP of at most 3840 pixels a side, which the server makes of what the source sent. One the server does not keep yet is fetched from its source first, and that answer is as the source sent it, in JPEG, PNG, GIF or WebP and of any size. Not found (`70`) is a picture not listed for the artist, or one that is no image.

| Parameter | |
|-------|---|
| `id` | the artist |
| `picture` | which one: the first 8 bytes of the SHA-256 of its `thumbnailUrl`, or of its `url` where it has none, as a signed big-endian integer in decimal |
| `whole` | `true` for the full size. Otherwise the small rendition |

The same number is always the same picture, though not always the same bytes, so a client may keep it for good.

### `koanChanges`

What changed in the library since a version, so a client brings its copy up to date without listing every album and song. The library is the same for every account, and so are the versions and what an answer names.

`/rest/koanChanges?since=<version>` (any role) answers `koanChanges`:

- `version`: the library as of this answer, to send as `since` next time. It is opaque.
- `songs`: how many songs the library holds, counting those on an album.
- `lastModified`: the library's date as `getIndexes` gives it, no newer than the answer, for a client that later has only that to go by.
- `full`: the server cannot say what changed, and the answer names nothing. The client has to list the library. It is so when `since` is left out, is not a version this server gave, or is too far back; after the server is updated, since another build may publish more of each song; after its database is restored from a backup; and when more than 5,000 songs would be named.
- an `album` per album something changed on, as `getAlbum` answers it, with the songs to write. That is all of them when the album changed, or a song joined or left it, or changed its artist, genre or credits, which the album's other songs are published by. When only a song's own fields did, such as its title or number, it is that song alone, so **a song an album does not list is not one that has left it**: those are `removed`, or on another album. A song moved to another album is on the album it is on now.
- an `artist` per artist changed, and per artist of the albums sent, as `getArtists` lists them. The albums of an artist whose name changed are sent too; those of one whose MusicBrainz id or sort name did are not.
- a `removed` per song no longer in the library, with its `id`. Albums and artists are not named: one with no songs left is gone.

Everything in one answer is read from the library at one moment. A client:

- applies an answer and keeps its `version` together, in one transaction, so an answer half applied is never built on. Applying the same answer again changes nothing.
- writes the songs named before it removes any, so that one the server gave a new id can be recognised.
- compares `songs` with what it then holds, and lists the library when they differ.
- asks for the version before listing the library, and keeps it only if the library is still at that version afterwards. Listing is paged by offset, and a song removed during it hides another from the pages.

An app linked to the server is told when to ask: see [the link](link-protocol.md#the-library).

A cover replaced without any other change is not named. Covers are fetched and kept by id, apart from the library.

### `koanAlbumInfo`

What has been written about the server's albums, asked of its [metamuse](../configuration.md#metamuse) ahead of time, so that a page has it at once and every device sees the same answer.

`getAlbumInfo2` and `getAlbumInfo` (role `user`, Subsonic's `id`, an album's) answer `albumInfo` with Subsonic's `notes` (plain text, a paragraph to a line) and `musicBrainzId`, and koan's:

| Field | |
|-------|---|
| `koanNotesUrl` | the page the notes are from, to be linked wherever they are shown, as their licences ask |
| `koanNotesSource` | whose page it is, as `Wikipedia` |
| `koanAsked` | `false` where the server has no metamuse, so that no `notes` says nothing of the album |

An album nothing was found for, or any album where the server has no metamuse, is an `albumInfo` without `notes`. With nothing held, a lookup that failed is an error (`0`), and so is one that metamuse has not finished (`46`, koan's own), so a client does not remember either as nothing found.

kōan's apps ask this for an album synced from a server listing the extension, and keep Wikipedia's text for a week and any other answer, or none, for a day. For an album only on the device they ask `koanMetamuseAlbum`, where the server lists `koanMetamuse` as well.

### `koanInfoRefresh`

`refresh=true` on `getArtistInfo2`, `getAlbumInfo2`, `getAlbumInfo`, `koanMetamuseArtist` and `koanMetamuseAlbum` has the artist or album looked up again, whatever the server holds, and has its metamuse ask its sources again for what they were not asked in the last ten minutes. For an album, error `46` means that metamuse is still looking: asking again waits for the rest and starts nothing over. What the server held stays until there is a new answer.

A server without the extension ignores the parameter.

### `koanCovers`

Many records' covers in one request, for a client keeping a library's covers on the device ahead of time. A cover fetched with `getCoverArt` costs a round trip each; this one costs a round trip per two hundred, and the server answers from the covers it has already made, reading files and decoding nothing.

`/rest/koanCovers` (role `user`) takes repeated `id`, the cover ids the library's albums carry (`coverArt`) or a track's id, which stands for its record, at most 200, and `size`, snapped as `getCoverArt` snaps it. It answers `application/vnd.koan.covers`: one frame per id, in the order asked, each

| Bytes | |
|-------|---|
| 2 | the id's length, big-endian |
| that many | the id as asked, UTF-8 |
| 1 | `0` a cover, `1` the record has no cover, `2` not held |
| 4 | the cover's length, big-endian; 0 unless it is a cover |
| that many | the cover, JPEG |

A cover is answered only where the server holds it ready at that size; it warms every album at 300 and 600. Anything else, an id that is neither an album's nor a track's, one it does not know, or an album whose cover it has not made, is `2`, and the client asks `getCoverArt` for it as before. A client reads a kind it does not know as `2`, so later kinds can be added. A client refuses a frame claiming a cover over 32 MB, and asks one by one for every id the stream did not answer, however it ended. A refusal (sign-in, too many ids, none) is the usual `subsonic-response` document instead of the stream.

kōan's apps use it for the cover preload when the server lists it, two hundred ids at a time, reading each answer only while the preload may go on, and fetch the rest, or every cover from a server without it, six at a time with `getCoverArt`. The preload starts a request only while none of a page's covers is in flight, pauses reading an answer while one is, and never delays a page's requests. A stream cut part way is asked once more for the ids it did not reach; a server that refuses or is unavailable is not asked again, and those ids go to `getCoverArt`. The server reads a few covers ahead of the frame it is sending and makes the rest as the answer is read, so a client reading slowly, or gone, holds little on the server.

