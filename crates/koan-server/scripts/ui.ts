// The web UI's player: the transport and Now Playing, the queue it keeps in
// the browser, the track menu, and keeping the session alive. Pages load in
// place through Datastar and the kit's navigation, so this script never swaps
// markup: it reads tracks from the rows the server drew, every address among
// them written by the server, and asks the server for the queue's rows.
import type { Track } from "koan/player";
import { Player, clock, dragged, fill, fmt } from "koan/player";
import * as z from "zod/mini";

// A credit as the server writes it for the player (`parts::credit::for_player`):
// each part's text and, for a credited artist, their page.
const Credit = z.array(z.object({ text: z.string(), href: z.string() }));
type Credit = z.infer<typeof Credit>;

type UiTrack = Track & {
  id: number;
  albumHref: string;
  properties: string;
  credit: Credit;
};

// The queue as stored, written when its tracks change; `start` is where it
// begins in the queue played, when only the rest from the playing track
// fitted. A queue an older page stored lacks some addresses, and has the
// others relative to the server.
const Stored = z.object({
  id: z.number(),
  src: z.string(),
  dur: z.number(),
  title: z.optional(z.nullable(z.string())),
  artist: z.optional(z.nullable(z.string())),
  album: z.optional(z.nullable(z.string())),
  cover: z.optional(z.nullable(z.string())),
  albumHref: z.optional(z.string()),
  properties: z.optional(z.string()),
  credit: z.optional(z.nullable(Credit)),
});
const Saved = z.object({ queue: z.array(z.unknown()), start: z.optional(z.number()), cur: z.optional(z.number()), pos: z.optional(z.number()) });
// Where in the queue, written as the music plays.
const Place = z.object({ cur: z.number(), pos: z.number() });

// The server groups history by day, and only the browser knows whose day.
document.cookie = `koan_tz=${-new Date().getTimezoneOffset()}; path=/; max-age=31536000; samesite=lax`;
const all = <E extends Element = HTMLElement>(sel: string, root: ParentNode = document) => [...root.querySelectorAll<E>(sel)];
const main = () => document.getElementById("main") ?? document;
// The transport bar, which stays from page to page.
const bar = document.getElementById("player");
// Where the server is: this script is two directories into it.
const server = new URL("../../", import.meta.url);

// --- Session ---------------------------------------------------------------
// The access cookie lasts minutes. Renewing spends the refresh cookie, which
// only /auth routes receive, for fresh ones; no token is ever visible here.
// Behind an authenticating proxy there is no refresh cookie, so the page asks
// the proxy's route first. The page names both.
const rawFetch = window.fetch.bind(window);
let renewing: Promise<number> | null = null;
let renewedAt = Date.now();
// Renewed this long after the last renewal, whatever the page is doing, so a
// queue left playing still has a session to stream with.
const RENEW_EVERY = 10 * 60 * 1000;
let renewal = setTimeout(() => renew(), RENEW_EVERY);
function renewed() {
  renewedAt = Date.now();
  clearTimeout(renewal);
  renewal = setTimeout(() => renew(), RENEW_EVERY);
}
const post = (path: string) =>
  rawFetch(path, { method: "POST", credentials: "same-origin" }).then((r) => r.status);
const first = bar?.dataset["renew"] ?? "";
const then = bar?.dataset["renewThen"] ?? "";
// What the server says to a session it will not renew. Any other failure is of
// the server's being away, such as a proxy's 503 or 404 while it restarts, and
// says nothing of the session.
const refused = (status: number) => status === 401 || status === 403;
const done = (status: number) => status >= 200 && status < 300;
// The status the renewal was answered with, 503 where nothing answered.
function renew() {
  renewing ??= post(first)
    .then((status) => (refused(status) ? post(then) : status))
    .then((status) => { if (done(status)) renewed(); return status; })
    .catch(() => 503)
    .finally(() => { renewing = null; });
  return renewing;
}
const sameOrigin = (input: RequestInfo | URL) =>
  new URL(input instanceof Request ? input.url : input, location.href).origin === location.origin;
// Every request this page makes, Datastar's included, renews once on a 401
// and retries; a session that the server will not renew reloads into the
// sign-in form. While the server is away the page stays, with its music, and
// the request fails as any other does then.
window.fetch = async (input, init) => {
  const r = await rawFetch(input, init);
  if (r.status !== 401 || !sameOrigin(input)) return r;
  const status = await renew();
  if (!done(status) && !refused(status)) return new Response(null, { status: 503 });
  if (done(status)) {
    const again = await rawFetch(input, init);
    if (again.status !== 401) return again;
  }
  location.reload();
  return r;
};
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && Date.now() - renewedAt > RENEW_EVERY) renew();
});

// --- Player ----------------------------------------------------------------
const STORE = "koan.queue";
const PLACE = "koan.place";
// Most a queue too large for storage keeps: the playing track and those after.
const KEPT = 2000;
let storedKey: string | null = null;
// The part of the queue stored: all of it, or what fitted from `storedStart`.
let storedStart = 0;
let storedEnd = Infinity;
function storeQueue(queue: UiTrack[], cur: number) {
  try {
    localStorage.setItem(STORE, JSON.stringify({ queue }));
    storedStart = 0;
    storedEnd = Infinity;
    return;
  } catch {}
  // Past the quota: what is still to play, so a restore does not bring back
  // an older queue.
  const start = Math.max(cur, 0);
  try {
    const kept = queue.slice(start, start + KEPT);
    localStorage.setItem(STORE, JSON.stringify({ queue: kept, start }));
    storedStart = start;
    storedEnd = start + kept.length;
  } catch {
    // Not tried again until the queue changes.
    storedStart = 0;
    storedEnd = Infinity;
    console.warn("koan: the queue is too large to keep for the next visit");
    localStorage.removeItem(STORE);
    localStorage.removeItem(PLACE);
  }
}
const save = (from?: number) => {
  const { queue, cur } = player;
  try {
    const key = queue.map((t) => t.id).join();
    // Stored again when the tracks change, or when the playing one has left
    // the part of a queue too large to store whole.
    const outside = cur >= 0 && (cur < storedStart || cur >= storedEnd);
    if (key !== storedKey || outside) { storedKey = key; storeQueue(queue, cur); }
    localStorage.setItem(PLACE, JSON.stringify({ cur: cur - storedStart, pos: from ?? player.position }));
  } catch {}
};
// Every change the player reports saves (a pause and a seek among them), and
// so does leaving: the clock that saves while playing stops in a hidden tab,
// so hiding it and closing it save where the music had got to.
document.addEventListener("visibilitychange", () => { if (document.hidden) save(); });
window.addEventListener("pagehide", () => save());
const player = new Player<UiTrack>({ onChange: render });

function parseCredit(text: string | undefined): Credit {
  if (!text) return [];
  try {
    return Credit.safeParse(JSON.parse(text)).data ?? [];
  } catch {
    return [];
  }
}

// A track as its row carries it.
function trackOf(li: HTMLElement): UiTrack {
  const d = li.dataset;
  return {
    id: Number(d["id"]) || 0,
    src: d["src"] ?? "",
    dur: Number(d["dur"]) || 0,
    title: d["title"],
    artist: d["artist"],
    album: d["album"],
    cover: d["cover"] || null,
    albumHref: d["albumHref"] ?? "",
    properties: d["properties"] ?? "",
    credit: parseCredit(d["credit"]),
  };
}

// A track's artist credit as it reads: each credited artist's name a link to
// them, the text joining the names plain. A track with no parts is its artist.
const creditOf = (t: UiTrack): Credit => (t.credit.length ? t.credit : t.artist ? [{ text: t.artist, href: "" }] : []);
function linkNode(href: string, text: string) {
  const a = document.createElement("a");
  a.href = href;
  a.textContent = text;
  return a;
}
const creditNodes = (t: UiTrack) =>
  creditOf(t).map(({ text, href }) => (href ? linkNode(href, text) : document.createTextNode(text)));

function render({ queue, cur, playing, track, trouble }: Player<UiTrack>) {
  for (const el of all("[data-ctl=play]")) el.setAttribute("aria-pressed", String(playing));
  for (const el of all("[data-np=title]")) el.textContent = track ? track.title ?? "" : "Nothing playing";
  for (const el of all("[data-np=artist]")) el.replaceChildren(...(track ? creditNodes(track) : []));
  // In the bar the trouble takes the artist's line.
  for (const el of all("[data-np=trouble]")) el.textContent = trouble;
  for (const el of all("#player [data-np=artist]")) el.hidden = !!trouble;
  for (const el of all("[data-np=sep]")) el.hidden = !(track && creditOf(track).length && track.album);
  for (const el of all<HTMLAnchorElement>("a[data-np=album]")) {
    el.textContent = track?.album ?? "";
    if (track && track.albumHref) el.href = track.albumHref;
    else el.removeAttribute("href");
  }
  for (const el of all<HTMLImageElement>("img[data-np=cover]")) {
    const src = track && track.cover;
    el.hidden = !src;
    if (src && el.getAttribute("src") !== src) { el.classList.remove("missing"); el.src = src; }
  }
  for (const el of all("[data-np=wash]")) {
    if (track?.cover) el.dataset["wash"] = `${track.cover}&wash=true`;
    else delete el.dataset["wash"];
  }
  document.querySelector(".wash")?.classList.toggle("still", !playing);
  for (const el of all("[data-np=len]")) el.textContent = fmt(track ? track.dur : 0);
  for (const el of all<HTMLInputElement>("input[data-ctl=seek]")) el.max = String(track ? track.dur : 0);
  for (const el of all<HTMLProgressElement>("progress[data-np=progress]")) el.max = track && track.dur ? track.dur : 1;
  mark();
  askForQueue(queue);
  tick();
  ticking(playing);
  save();
  // A menu open on a queue row would act on the place it had, once the
  // queue itself changes.
  const key = queue.map((t) => t.id).join();
  if (key !== queueKey && menu?.hasAttribute("data-queued") && menu.matches(":popover-open")) menu.hidePopover();
  queueKey = key;
  void cur;
}
let queueKey = "";

// The rows of the track playing marked, in the library and in the queue.
function mark(rows = all("li[data-id]", main())) {
  const { track, cur } = player;
  for (const li of rows) {
    const queued = li.dataset["q"];
    const on = queued !== undefined ? Number(queued) === cur : !!track && Number(li.dataset["id"]) === track.id;
    li.classList.toggle("playing", on);
  }
}
// The pieces of a long list come by themselves, after the page has been drawn.
new MutationObserver((changes) => {
  for (const { target, addedNodes } of changes) {
    if (!(target instanceof Element) || !target.matches("[data-pieces]")) continue;
    for (const piece of addedNodes) if (piece instanceof Element) { mark(all("li[data-id]", piece)); coverAgain(piece); }
  }
}).observe(main(), { childList: true, subtree: true });

// The queue page's list asks the server for the rows of the queue held here
// whenever the two differ. The list names the queue it was drawn for.
// A queue asked for is not asked for again until its answer has had time to
// arrive: an answer that failed (the server unavailable, the network down)
// leaves the list as it was, and it is asked for again then, at most this
// often.
const ASK_AGAIN = 5000;
// The list is of the first of a long queue, and this many longer each time its
// end comes into view: a phone lays out thousands of rows for a second or more.
const PART = 150;
let longest = PART;
let asked = { key: "", at: 0 };
let askAgain = 0;
function askForQueue(queue: UiTrack[]) {
  const list = document.getElementById("queue");
  if (!list) return;
  const ids = queue.slice(0, longest).map((t) => t.id).join(",");
  const key = queue.length > longest ? `${ids}/${queue.length}` : ids;
  if (list.dataset["drawn"] === key) return;
  if (asked.key === key && Date.now() - asked.at < ASK_AGAIN) return;
  asked = { key, at: Date.now() };
  window.dispatchEvent(new CustomEvent("koan-queue", { detail: key }));
  clearTimeout(askAgain);
  askAgain = setTimeout(() => askForQueue(player.queue), ASK_AGAIN);
}

// What a page shows of the player, and the sort and filter row open on a wide
// screen: done as the page loads, and again whenever the server has put
// something on it.
function shown() {
  if (wide.matches) for (const d of all<HTMLDetailsElement>("details.browse", main())) d.open = true;
  render(player);
}
document.addEventListener("datastar-fetch", (e) => {
  if (!(e instanceof CustomEvent)) return;
  // Datastar hears the event too, and has changed the page once it has gone round.
  if (e.detail.type === "datastar-patch-elements") queueMicrotask(shown);
  // A visit to a page of a newer release loads it whole, which would stop the
  // music: it is loaded in place while something plays, and asks again next time.
  if (e.detail.type === "datastar-outdated" && player.playing) e.preventDefault();
});

const dragging = dragged("input[data-ctl=seek]");

let lastSave = 0;
function tick() {
  const { track } = player;
  const p = track ? player.position : 0;
  const held = dragging();
  for (const el of all("[data-np=pos]")) el.textContent = fmt(held ? held.valueAsNumber : p);
  for (const el of all<HTMLInputElement>("input[data-ctl=seek]")) {
    if (el !== held) el.value = String(p);
    fill(el, player.buffered);
  }
  for (const el of all<HTMLProgressElement>("progress[data-np=progress]")) el.value = p;
  if (track && Date.now() - lastSave > 5000) { lastSave = Date.now(); save(p); }
}
const ticking = clock(tick);

const shuffle = (a: UiTrack[]) => {
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    const t = a[i];
    const u = a[j];
    if (t && u) { a[i] = u; a[j] = t; }
  }
  return a;
};

// The page's list to be played whole: a record's, or a playlist's.
const LIST = "[data-context=album]";
const theList = () => main().querySelector<HTMLElement>(LIST);

// The rows of a list that the page has without a gap, from the first one on or
// around `li`. A long list is in pieces: the last of them may be on their way,
// and just after going back those out of sight are empty until each is put back.
function run(list: HTMLElement | null, li?: HTMLElement) {
  if (!list) return [];
  const pieces = all(".row-piece", list);
  if (!pieces.length) return all("li[data-id]", list);
  const has = (i: number) => !!pieces[i]?.childElementCount;
  let first = li ? pieces.findIndex((piece) => piece.contains(li)) : 0;
  let last = first;
  while (has(first - 1)) first--;
  while (has(last + 1)) last++;
  return pieces.slice(first, last + 1).flatMap((piece) => all("li[data-id]", piece));
}

// What a list has before and after `rows`, which is nothing where the page has
// all of it. The server is asked for the others, since the page stops at what
// it has as soon as it is left.
async function around(list: HTMLElement | null, rows: HTMLElement[]) {
  const at = list?.dataset["others"];
  const lacks = list?.querySelector("a[data-visit=rest]:not([hidden]), .row-piece:empty");
  if (!at || !lacks) return { before: [], after: [] };
  const opened = all("li[data-id]", list).filter((li) => !li.closest("[data-pieces]")).map(trackOf);
  // A row says which of the list it is.
  const place = Number(rows[0]?.querySelector(".n")?.textContent ?? 1) - 1;
  try {
    const r = await fetch(at);
    // A proxy in front may lead to a sign-in page of its own.
    if (!r.ok || r.redirected) throw new Error(r.statusText);
    const others = all("li[data-id]", new DOMParser().parseFromString(await r.text(), "text/html"));
    const whole = [...opened, ...others.map(trackOf)];
    return { before: whole.slice(0, place), after: whole.slice(place + rows.length) };
  } catch {
    window.dispatchEvent(new CustomEvent("kit-flash", { detail: { message: "The rest of the list could not be read. Try again.", bad: true } }));
    return null;
  }
}

// Plays a list from the i-th of `rows`: those that the page has at once, and
// the others around them as they come, unless something else has been played by
// then. Of a list to be shuffled, all that is still to play is shuffled again
// with them.
async function playList(list: HTMLElement | null, rows = run(list), i = 0, shuffled = false) {
  longest = PART;
  const tracks = rows.map(trackOf);
  player.play(shuffled ? shuffle(tracks) : tracks, i);
  const played = player.queue;
  const others = await around(list, rows);
  if (!others || player.queue !== played) return;
  const { before, after } = others;
  if (!before.length && !after.length) return;
  if (shuffled) player.follow(shuffle([...played.slice(player.cur + 1), ...after]));
  else player.surround(before, after);
}

// Queues the whole of the page's list once the part that is not shown has come.
async function queueList(button: Element) {
  if (button.classList.contains("busy")) return;
  const list = theList(), rows = run(list), tracks = rows.map(trackOf);
  button.classList.add("busy");
  const others = await around(list, rows);
  button.classList.remove("busy");
  if (others) player.append([...tracks, ...others.after]);
}

function act(name: string | undefined, el: Element) {
  const row = el.closest<HTMLElement>("li");
  switch (name) {
    case "play": return playList(theList());
    case "shuffle": return playList(theList(), undefined, 0, true);
    case "queue": return queueList(el);
    case "longer": longest += PART; return askForQueue(player.queue);
    case "add": return row && player.append([trackOf(row)]);
    case "menu": {
      if (!row) return;
      const r = el.getBoundingClientRect();
      return openMenu(row, r.right, r.bottom);
    }
    case "remove": return row && player.remove(Number(row.dataset["q"]));
    case "clear": return player.clear();
  }
}

function pick(li: HTMLElement) {
  const queued = li.dataset["q"];
  if (queued !== undefined) return player.playAt(Number(queued));
  const list = li.closest<HTMLElement>(LIST);
  if (list) {
    const rows = run(list, li);
    return playList(list, rows, rows.indexOf(li));
  }
  player.playNow([trackOf(li)]);
}

// --- Track menu ------------------------------------------------------------
// What the apps' context menu offers on a track, for any track row: opened by
// right-click, a long press, or the row's ⋯ on a phone. Favourite, share and
// forget press the row's or the page's own buttons, so they behave as those do.
const menu = document.getElementById("track-menu");
function item(label: string, run: () => void, named = false) {
  const b = document.createElement("button");
  b.type = "button";
  b.setAttribute("role", "menuitem");
  if (named) b.className = "normal-case";
  b.textContent = label;
  b.addEventListener("click", () => { menu?.hidePopover(); run(); });
  return b;
}
// Somewhere to go, from an address the server wrote into the row: a link, which loads in place as any other does.
function place(label: string, href: string, named = false) {
  const a = linkNode(href, label);
  a.setAttribute("role", "menuitem");
  if (named) a.className = "normal-case";
  a.addEventListener("click", () => menu?.hidePopover());
  return a;
}
const group = (items: HTMLElement[]) => (items.length ? [document.createElement("hr"), ...items] : []);
function openMenu(li: HTMLElement, x: number, y: number) {
  if (!menu) return;
  const t = trackOf(li);
  const heart = li.querySelector<HTMLElement>("[data-fav]");
  const share = li.querySelector<HTMLElement>("[data-share]");
  const mine = [];
  if (heart) {
    const on = heart.getAttribute("aria-pressed") === "true";
    mine.push(item(on ? "Remove Favourite" : "Favourite Track", () => heart.click()));
  }
  if (share) mine.push(item("Share Track", () => share.click()));
  // A play in History: forgotten through the page's own Forget, as the
  // apps' Remove from History is, so it is the one way plays leave.
  const play = li.closest("#history") && li.querySelector<HTMLInputElement>("input[type=checkbox][value]");
  const forget = play
    ? [item("Remove from History", () => {
        for (const box of all<HTMLInputElement>("#history input:checked")) box.checked = false;
        play.checked = true;
        play.dispatchEvent(new Event("change", { bubbles: true }));
        document.querySelector<HTMLElement>("[data-forget]")?.click();
      })]
    : [];
  const queued = li.dataset["q"] !== undefined
    ? [item("Remove from Queue", () => player.remove(Number(li.dataset["q"])))]
    : [];
  const places = [];
  if (t.albumHref) places.push(place("Go to Album", t.albumHref));
  // Each artist a collaboration credits, by name where there are several.
  const artists = creditOf(t).filter(({ href }) => href);
  for (const { text, href } of artists) {
    places.push(place(artists.length === 1 ? "Go to Artist" : `Go to ${text}`, href, artists.length > 1));
  }
  const about = t.properties ? [place("Properties…", t.properties)] : [];
  const head = document.createElement("p");
  head.className = "heading";
  head.textContent = [t.title, t.artist].filter(Boolean).join(" · ");
  menu.replaceChildren(
    head,
    item("Play", () => pick(li)),
    item("Play Next", () => player.playNext([t])),
    item("Add to Queue", () => player.append([t])),
    ...group(mine),
    ...group(places),
    ...group(forget),
    ...group(queued),
    ...group(about),
  );
  // A queue row's place moves when the queue does; see render.
  menu.toggleAttribute("data-queued", li.dataset["q"] !== undefined);
  if (!menu.matches(":popover-open")) menu.showPopover();
  if (wide.matches) {
    const r = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(8, Math.min(x, innerWidth - r.width - 8))}px`;
    menu.style.top = `${Math.max(8, Math.min(y, innerHeight - r.height - 8))}px`;
  } else {
    menu.style.left = menu.style.top = "";
  }
  menu.querySelector("button")?.focus();
}
// A manual popover: the press that opens it ends on the row (a touch stays
// captured by what it went down on), which a light-dismissing popover would
// take for a click outside. It closes on the next press outside it, Escape,
// or leaving the page; the press that closes it does nothing else, as with
// the apps' menus.
let dismissed = false;
const closeMenu = () => {
  if (!menu || !menu.matches(":popover-open")) return false;
  menu.hidePopover();
  return true;
};
document.addEventListener("pointerdown", (e) => {
  if (menu && !(e.target instanceof Node && menu.contains(e.target)) && closeMenu()) dismissed = true;
}, true);
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeMenu(); });
menu?.addEventListener("keydown", (e) => {
  const items = [...menu.querySelectorAll<HTMLElement>("[role=menuitem]")];
  const at = items.findIndex((i) => i === document.activeElement);
  const to = { ArrowDown: at + 1, ArrowUp: at > 0 ? at - 1 : -1, Home: 0, End: -1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  items.at(to % items.length)?.focus();
});
const menuRow = (e: Event) => e.target instanceof Element && e.target.closest<HTMLElement>("li[data-id]");
document.addEventListener("contextmenu", (e) => {
  const li = menuRow(e);
  if (!li || !(e.target instanceof Element) || e.target.closest("a:not(.t a), input")) return;
  e.preventDefault();
  // The keyboard's menu key has no pointer: open it at the row.
  const r = li.getBoundingClientRect();
  openMenu(li, e.clientX || r.left + 24, e.clientY || r.bottom);
});
// iOS fires no contextmenu on a long press, so a touch held still opens it,
// and the click that follows the lift is not a pick.
let press = 0, pressed = false, pressAt: [number, number] | null = null;
document.addEventListener("pointerdown", (e) => {
  const li = e.pointerType === "touch" && menuRow(e);
  if (!li || !(e.target instanceof Element) || e.target.closest("a:not(.t a), button, input, label")) return;
  pressAt = [e.clientX, e.clientY];
  pressed = false;
  press = setTimeout(() => { pressed = true; openMenu(li, e.clientX, e.clientY); }, 500);
});
document.addEventListener("pointermove", (e) => {
  if (pressAt && Math.hypot(e.clientX - pressAt[0], e.clientY - pressAt[1]) > 10) clearTimeout(press);
});
for (const type of ["pointerup", "pointercancel", "scroll"]) {
  document.addEventListener(type, () => {
    clearTimeout(press);
    pressAt = null;
    // Not every browser sends that click, so the guard lapses on its own.
    if (pressed || dismissed) setTimeout(() => { pressed = dismissed = false; }, 350);
  }, { passive: true, capture: true });
}
document.addEventListener("click", (e) => {
  if (pressed || dismissed) { pressed = dismissed = false; e.preventDefault(); e.stopPropagation(); }
}, true);

// --- Invites ---------------------------------------------------------------
// The email goes out as rich text where the clipboard takes it, so pasting
// into a mail client keeps the button. Datastar can write only plain text.
async function copyEmail(button: Element) {
  const email = document.getElementById("invite-email");
  const html = email instanceof HTMLTemplateElement ? email.innerHTML : "";
  const invite = document.getElementById("invite-text");
  const text = invite instanceof HTMLTextAreaElement ? invite.value : "";
  try {
    await navigator.clipboard.write([new ClipboardItem({
      "text/html": new Blob([html], { type: "text/html" }),
      "text/plain": new Blob([text], { type: "text/plain" }),
    })]);
  } catch {
    await navigator.clipboard.writeText(text);
  }
  button.textContent = "Copied";
}
document.addEventListener("click", (e) => {
  if (!(e.target instanceof Element)) return;
  const email = e.target.closest("[data-copy-email]");
  if (email) { copyEmail(email); return; }
  const ctl = e.target.closest<HTMLElement>("[data-ctl]");
  if (ctl) {
    const which = ctl.dataset["ctl"];
    if (which === "play") player.toggle();
    else if (which === "prev") player.prev();
    else if (which === "next") player.next();
    return;
  }
  const a = e.target.closest<HTMLElement>("[data-act]");
  if (a) { e.preventDefault(); act(a.dataset["act"], a); return; }
  const li = e.target.closest<HTMLElement>("li[data-id]");
  if (li && !e.target.closest("a, button, input, label")) pick(li);
});
document.addEventListener("keydown", (e) => {
  if (e.key !== "Enter" && e.key !== " ") return;
  const li = e.target instanceof Element && e.target.closest<HTMLElement>("li[data-id]");
  if (li && e.target === li) { e.preventDefault(); pick(li); }
});
document.addEventListener("input", (e) => {
  if (e.target instanceof HTMLInputElement && e.target.matches("input[data-ctl=seek]")) {
    for (const el of all("[data-np=pos]")) el.textContent = fmt(Number(e.target.value));
    fill(e.target);
  }
});
document.addEventListener("change", (e) => {
  if (e.target instanceof HTMLInputElement && e.target.matches("input[data-ctl=seek]")) player.seek(Number(e.target.value));
});
// A cover that is not there leaves an empty tile rather than a broken image. It
// may be the connection that was not there, so it is asked for again once that
// is back, and as a tile that was held while the page was left is shown again.
function coverAgain(where: ParentNode) {
  for (const img of all<HTMLImageElement>("img.missing[data-missed]", where)) {
    img.src = img.dataset["missed"] ?? "";
    delete img.dataset["missed"];
    img.classList.remove("missing");
  }
}
window.addEventListener("online", () => coverAgain(document));
document.addEventListener("error", (e) => {
  if (!(e.target instanceof HTMLImageElement)) return;
  // The viewer shows its own small rendition instead.
  if (e.target.closest("dialog.viewer")) return;
  e.target.classList.add("missing");
  // With no source the image draws as its own empty box, not a broken icon.
  const src = e.target.getAttribute("src");
  if (src) e.target.dataset["missed"] = src;
  e.target.removeAttribute("src");
}, true);

// The sort and filter row stands open on a wide screen; on a phone it is one
// disclosure that opens as a sheet.
const wide = matchMedia("(min-width: 721px)");

function onServer(address: string | null | undefined) {
  if (!address) return "";
  const { pathname, search } = new URL(address, server);
  return pathname + search;
}

// Pick up where the last visit left off, paused.
function restore() {
  try {
    const saved = Saved.safeParse(JSON.parse(localStorage.getItem(STORE) || "null")).data;
    if (!saved) return;
    const place = Place.safeParse(JSON.parse(localStorage.getItem(PLACE) || "null")).data;
    const queue: UiTrack[] = saved.queue.flatMap((raw) => {
      const t = Stored.safeParse(raw).data;
      if (!t) return [];
      return [{
        id: t.id, src: onServer(t.src), dur: t.dur,
        title: t.title ?? undefined, artist: t.artist ?? undefined, album: t.album ?? undefined,
        cover: onServer(t.cover) || null, albumHref: onServer(t.albumHref), properties: onServer(t.properties),
        credit: (t.credit ?? []).map(({ text, href }) => ({ text, href: onServer(href) })),
      }];
    });
    storedKey = saved.start ? null : queue.map((t) => t.id).join();
    const cur = place ? place.cur : saved.cur ?? -1;
    player.set(queue, Math.max(cur, -1), (place ? place.pos : saved.pos) || 0);
  } catch {}
}
restore();
shown();
