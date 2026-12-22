# Cache management

When you play remote tracks, kōan downloads them to a local cache so later plays read from disk.

## Check cache status

```bash
koan cache status
```

Shows the total size, number of cached tracks, and the cache directory path.

## Cache location

Default: `~/.config/koan/cache/`

Override with:
```toml
[remote]
cache_dir = "/path/to/custom/cache"
```

Or: `KOAN_REMOTE__CACHE_DIR=/path/to/custom/cache`

## How far ahead to download

```toml
[remote]
download_ahead = 3
```

The number of tracks past the playing one that are fetched before they are reached. Unset, it fetches 250 tracks past the playing one and follows the cursor from there, so a queue holding a whole library does not download the whole library. `4294967295` fetches the whole queue however long, which is what to want before taking a long queue somewhere without a connection. A small number keeps a long queue from downloading in full when it will be listened to with a connection anyway. `0` fetches only the track being played: nothing plays gaplessly, since the decoder has nothing to read ahead into, and each track waits for its download before it starts. `1` is the least that keeps gapless playback. Settings → Storage → **Download ahead** is a slider from 0 through 1, 2, 3, 5, 10, 25, 50, 100 and 250 to ∞, the whole queue.

## Offlined and cached

Two words, for two different things:

- **Offlining** is asking kōan to keep something on this device. It is what you want: an offlined track downloads by itself, and eviction never takes it. It stays until you unoffline it.
- **Caching** is what is on this device now. Everything you play from a server is cached, offlined or not; what is cached only to play goes when the cache needs the room.

Favourites play no part in either: the heart is taste, the disk is storage.

**Offline** (in the library's and the queue's menus, **Offline All** on a record or an artist) fetches tracks now, behind what is playing. A track already cached to play is offlined where it is, with nothing fetched again. **Unoffline** leaves the files on the device but cached as anything played is, for eviction to take in its turn, at once if the cache is over its limit; an offlined track that has not arrived yet is then fetched no more, unless the queue needs it to play. **Remove Cached Files…** deletes a pick's files, and unofflines what of it was offlined. The menus offer **Offline** only while something in what you picked is not offlined, and **Unoffline** only while something is.

Beside every track a mark says where its file is:

| Mark | Means |
|---|---|
| Empty cloud | On the server, not on this device |
| Solid cloud | Cached to play: goes when the cache needs the room |
| Empty disk | Offlined, still to download |
| Solid disk | Offlined and here: stays until you unoffline it |
| Dotted disk | Offlined, still to download, and the server cannot be reached |
| Ring | Downloading |

Settings → Storage shows the same key.

The **Offlined** page lists what you offlined, arrived or not; the **Downloaded** page, and the **downloaded** browse filter, list what is on this device, cached or in your library folders, offlined or not. Working offline is the downloaded filter applied everywhere. On either page an artist is listed only when every track on their records is offlined, or here, so an artist page opened from there holds nothing you would have to fetch. Wherever a server's record is listed, a bar along the foot of its sleeve shows how much of it is on this device, so one track here and the whole record read apart.

On iPhone and iPad an offlined download is kept in the app's own storage, out of the system's cache folder, which iOS empties when the device runs short of space; unofflining moves it back. Neither is backed up to iCloud. Files cached to play stay in the cache folder. kōan checks its downloads against the disk at each start and each time the app comes forward: a file that has gone is forgotten, so the library stops showing it as on the device, and an offlined one is fetched again once the server can be reached. A track that is found missing as it is about to play is fetched again rather than skipped.

What you offline is recorded in the library the moment you ask, not when the files arrive, so an offlined track is owed until its file is on the device. Each start of kōan fetches what is still owed, including after iOS has suspended or closed the app part way through. When the server comes back after being out of reach (the network returns, the link reconnects, or the iPhone app comes forward again), kōan fetches both what is owed and what failed while the server was away, with nothing for you to do. Cancelling a download ends what is owed. Only downloads lost to the network are tried again; one that failed for its own reasons, such as a file missing on the server, stays failed until you retry it. Clearing the cache, or a download's file, ends the ask as well.

While the server cannot be reached, a track whose download is still waiting shows as not on this device, in the lists and on the Downloads page, so a waiting download is never mistaken for a kept one. The page's heading says how many of the downloads you asked for have not arrived yet, counting the ones still waiting their turn. Below the transfers running, the page lists every track still waiting its turn, whether you offlined it or it is being cached to play, in the order the download queue will take it: the playing track first, then the queue, then what you asked for. It reorders as soon as another track plays or the queue changes. Finished and failed downloads are listed last, under the queue, until they are cleared. The first 200 are listed by name with an estimated size (from each track's bit rate and length) and the rest counted; each can be cancelled from there. Running downloads show their speed, how much has arrived and how long the rest will take. The heading says how many you asked for are queued, roughly how much is still to come, and on a line of its own how long that will take at the current speed, how much is cached against the limit, and warns when what is coming is more than the cache keeps. Under it a bar shows the cache by kind against the limit: offlined downloads, files cached to play, and kept covers. Settings → Storage draws the same bar. When offlined downloads alone pass the limit they are drawn in red, since nothing evicts them, and kept covers are left alone: trimming them could not bring the cache under.

## Offline

**Work offline** (near the top of Settings → Server, or the banner shown while the server cannot be reached) narrows the library to what can play on this device and asks nothing of the server until it is turned off or kōan quits; it is not kept across launches. On iPhone and iPad it also comes on by itself while the server has been unreachable for a few seconds with the app open, and lifts when the server comes back. Offline what you want to have with you: what was only cached to play may have been evicted by then.

On iPhone and iPad, while kōan is open with downloads you asked for still to arrive, it runs a background task (iOS 26's continued processing), which keeps the app fetching whether or not it is in front and shows how many tracks have arrived of how many in a Live Activity on the Lock Screen and in the Dynamic Island, until nothing is left to arrive. Tracks fetched only to play start none. Leaving the app with downloads still to fetch and no task running starts one then. Stopping it there cancels nothing: the downloads stay owed and carry on when kōan is next opened, and no new activity appears until you ask for more downloads. Where iOS will not start the task, the transfers already running get the half-minute iOS gives any app to finish. If nothing arrives for most of a minute, the task ends rather than sit there making no progress.

## Size limit

```toml
[remote]
cache_limit = "50GB"
```

In Settings → Storage this is **Keep cached files**: up to a limit (in GB), without limit, or only what plays next, which writes `cache_limit = "0"`.

With a limit set, the queue is fetched only as far ahead as the limit allows, and no further than `download_ahead`: the playing track, and the next unless `download_ahead` is 0 (gapless playback reads ahead), then each following track while the cache stays under the limit. The rest of the queue waits and is fetched as the cursor reaches it. Without this a long queue downloaded in full and then could not be evicted.

Eviction takes downloads fetched for playback, least recently used first, kept covers going before any of them. Tracks already played from the queue are among them, as is anything past the window above. It never takes an offlined download: offlined downloads alone over the limit leave the cache over it, and the Downloads page and Settings → Storage say so.

It works a file at a time, so a part-played album loses only the tracks already played. It never takes a track in the window ahead of the cursor. Favourites are no protection: offline what you want kept. Eviction runs at startup, whenever the cursor moves, at most once a minute as downloads land, and as soon as the limit changes in Settings. A jump to tracks not yet fetched therefore makes room for them before they arrive. Size comes from the database, not a filesystem walk.

If no `cache_limit` is set, nothing is evicted and the cache grows without bound.

### No cache

`cache_limit = "0"` keeps no cache. The tracks `download_ahead` reaches are fetched as usual, and every other track fetched to play is deleted once the cursor has passed it. Offlined downloads stay until you unoffline or remove them, so this is the setting for a phone that should hold what was offlined and nothing else.

## Manual eviction

```bash
koan cache evict          # run LRU eviction based on cache_limit
```

## Clear everything

```bash
koan cache clear          # delete all cached downloads
```

In Settings → Storage, **Remove** offers both: **Cached files** deletes what was cached to play and keeps what you offlined; **Everything** deletes every download, offlined ones too, and unofflines them.
