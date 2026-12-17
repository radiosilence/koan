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

/* The first picture of the row a third of the way down, and, as the foot of the page nears, on towards the bottom, so the
 * last rows lead in their turn. Pictures stand in the document's order, so the row is found by halving. */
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
  return items[at];
}

function wash() {
  for (const dialog of [...document.querySelectorAll("dialog[open]")].reverse()) {
    const own = dialog.querySelector("[data-wash]");
    if (own) return own.dataset.wash;
  }
  const lead = scrollY >= LEADS_FROM && items.length > 0 ? leading() : undefined;
  if (lead?.dataset.washItem) return lead.dataset.washItem;
  const page = [...document.querySelectorAll("[data-wash]")].find((el) => !el.closest("dialog"));
  return page?.dataset.wash ?? "";
}

/* Brings a layer in over the ones showing, which carry on with their own dissolves: the colours and the pace they change at
 * are the same the moment before and after, so a change part-way through another shows no seam. */
function dissolve(layer) {
  started = performance.now();
  field.append(layer);
  const coming = layer.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: DISSOLVE,
    easing: "ease-in-out",
  });
  coming.onfinish = () => {
    while (layer.previousSibling) layer.previousSibling.remove();
    if (layer.localName !== "img") layer.remove();
  };
}

async function turn() {
  timer = 0;
  const url = wanted;
  if (url === showing) return;
  let layer = document.createElement("div");
  if (url !== "") {
    layer = new Image();
    layer.alt = "";
    layer.src = url;
    try {
      await layer.decode();
    } catch {
      layer = document.createElement("div"); // Not to be had, so there is none.
    }
    if (url !== wanted) return;
  }
  showing = url;
  if (layer.localName === "img" || field.firstChild) dissolve(layer);
}

function settle() {
  const url = wash();
  if (url === wanted) return;
  wanted = url;
  if (timer === 0) timer = setTimeout(turn, Math.max(0, started + APART - performance.now()));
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
