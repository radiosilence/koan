/*
 * Which picture the page's wash is painted from, and how one becomes the next. The wash itself, its drift and its colour
 * are the stylesheet's (wash.css) and need none of this; a page whose wash never changes can leave it out.
 *
 * `data-wash` names the wash of a page's own picture, or of a dialog's, which comes first while the dialog is open.
 * `data-wash-item` names that of each picture in a listing: the one leading the page as it scrolls gives its wash, and
 * the page's own returns at the top.
 */

const DISSOLVE = 1200;
/* The least time between two pictures starting to come in: a flick past twenty shows a few of them. */
const APART = 250;
/* How far a page is scrolled before a picture leads it rather than the page. */
const LEADS_FROM = 8;

const field = document.querySelector(".wash > .wash-field");
let items = [];
let showing = field?.querySelector("img")?.dataset.url ?? "";
let wanted = showing;
let started = -Infinity;
let timer = 0;
let turns = 0;
let turned = 0;
/* Washes asked for and not yet shown, by address: the next picture's is here before the page reaches it. */
const coming = new Map();
const AHEAD = 6;

/* The picture at an address, decoded; a bare layer when it is not to be had. */
function fetched(url) {
  let picture = coming.get(url);
  if (!picture) {
    const image = new Image();
    image.alt = "";
    image.src = url;
    picture = image.decode().then(
      () => image,
      () => document.createElement("div"),
    );
    coming.set(url, picture);
    if (coming.size > AHEAD) coming.delete(coming.keys().next().value);
  }
  return picture;
}

/* The first picture of the row leading the page, and the pictures either side of that row. It is the row a third of the way
 * down, and, as the foot of the page nears, on towards the bottom, so the last rows lead in their turn. Pictures stand in
 * the document's order, so it is found by halving. */
function leading() {
  const height = innerHeight;
  const remaining = document.documentElement.scrollHeight - height - scrollY;
  const line = Math.max(height / 3, height - remaining);
  const top = (at) => items[at].getBoundingClientRect().top;
  let low = 0;
  let high = items.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (top(middle) <= line) low = middle + 1;
    else high = middle;
  }
  let at = low - 1;
  if (at < 0) return undefined;
  const row = top(at);
  while (at > 0 && Math.abs(top(at - 1) - row) < 1) at -= 1;
  return { item: items[at], before: items[at - 1], after: items[low] };
}

function wash() {
  for (const dialog of [...document.querySelectorAll("dialog[open]")].reverse()) {
    const own = dialog.querySelector("[data-wash]");
    if (own) return own.dataset.wash;
  }
  const lead = scrollY >= LEADS_FROM && items.length > 0 ? leading() : undefined;
  if (lead?.item.dataset.washItem) {
    for (const near of [lead.before, lead.after]) {
      const url = near?.dataset.washItem;
      if (url && url !== showing) fetched(url);
    }
    return lead.item.dataset.washItem;
  }
  const page = [...document.querySelectorAll("[data-wash]")].find((el) => !el.closest("dialog"));
  return page?.dataset.wash ?? "";
}

/* Brings a layer in over the ones showing, which carry on with their own dissolves: the colours and the pace they change at
 * are the same the moment before and after, so a change part-way through another shows no seam. */
function dissolve(layer) {
  started = performance.now();
  field.append(layer);
  const dissolving = layer.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: DISSOLVE,
    easing: "ease-in-out",
  });
  dissolving.onfinish = () => {
    while (layer.previousSibling) layer.previousSibling.remove();
    if (layer.localName !== "img") layer.remove();
  };
}

/* Shows the picture wanted once it is here. One that arrives after the page has moved on still shows, and the next follows
 * from it, so a page that never stops scrolling keeps changing. */
async function turn() {
  timer = 0;
  const url = wanted;
  if (url === showing) return;
  turns += 1;
  const at = turns;
  let layer = url === "" ? document.createElement("div") : await fetched(url);
  for (let wait; (wait = started + APART - performance.now()) > 0; ) {
    await new Promise((done) => setTimeout(done, wait));
  }
  // A newer one is showing, or the page is back at the picture that shows.
  if (at < turned || wanted === showing) return;
  turned = at;
  coming.delete(url);
  showing = url;
  // The same picture may still be dissolving out beneath.
  if (layer.isConnected) layer = layer.cloneNode();
  if (layer.localName === "img" || field.firstChild) dissolve(layer);
}

function settle() {
  const url = wash();
  if (url === wanted) return;
  wanted = url;
  timer ||= setTimeout(turn, Math.max(0, started + APART - performance.now()));
}

let asked = 0;
function ask() {
  asked ||= requestAnimationFrame(() => {
    asked = 0;
    settle();
  });
}

function read() {
  items = [...document.querySelectorAll("[data-wash-item]")];
  ask();
}

if (field) {
  addEventListener("scroll", ask, { passive: true });
  addEventListener("resize", ask, { passive: true });
  new MutationObserver((changes) => {
    if (changes.some((change) => !field.contains(change.target))) read();
  }).observe(document.body, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["data-wash", "data-wash-item", "open"],
  });
  read();
}
