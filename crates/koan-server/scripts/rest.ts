// The rest of a long list. A page is drawn with the first of its list, and says
// where the rest is (`#rest[data-rest]`): it is asked for by itself, and put
// after the first a part at a time, between which the browser draws a frame and
// hears a press. What is there is never compared with what comes.
//
// A list that is left is kept as it stands, not copied, and is put back as the
// page is gone back to: what is in sight at once, and the other parts after it.
// Until then an empty box as high as a part holds its place, so that the page is
// as long as it was.
//
// PROTOTYPE. `holding` does with askamastar's functions on `<body>` what would be
// askamastar's own to do.

/** How many lists are kept, as many as askamastar keeps pages. */
const KEPT = 8;
/** Between two parts as the server sends them. */
const BETWEEN = "<!--part-->";

type Held = {
  /** Each part in its order, or the box that holds its place. */
  readonly parts: HTMLElement[];
  /** The first tiles that have not come. */
  after: number;
  whole: boolean;
};

type Askamastar = {
  store: () => void;
  put: (elements: string) => void;
  recall: (at: string) => void;
  /** What came with a page that was kept, and goes as the server has answered. */
  old: Element[];
};

const lists = new Map<string, Held>();
const isAskamastar = (body: object): body is Askamastar => "store" in body && "put" in body && "recall" in body && "old" in body;
const restOf = () => document.getElementById("rest");
const here = () => document.body.dataset["at"] ?? "";
const frame = () => new Promise<number>((drawn) => requestAnimationFrame(drawn));

/** As many parts to a frame as leave it short: what a part costs is mostly after it is put there, so frames are timed and not this. */
function paced() {
  let many = 1, left = 0, last = 0;
  return async () => {
    if (left-- > 0) return;
    const now = await frame(), took = now - last;
    if (last) many = took > 34 ? Math.max(1, many >> 1) : took < 25 ? Math.min(12, many + 1) : many;
    last = now;
    left = many - 1;
  };
}
const isPart = (e: Element): e is HTMLElement => e instanceof HTMLElement;

const high = (part: HTMLElement) => `${part.getBoundingClientRect().height}px`;

/** How high a full part is, for those that are out of sight: each has as many tiles in it, and each tile is as high. */
function measure(rest: HTMLElement) {
  const first = rest.parentElement?.querySelector<HTMLElement>(".part");
  // On the element that no answer is compared with, or it would go with the first one.
  if (first?.offsetHeight) rest.style.setProperty("--part", high(first));
}
addEventListener("resize", () => { const rest = restOf(); if (rest) measure(rest); });

/** Asks for what has not come yet, and puts it at the end as it does. */
async function fill(rest: HTMLElement, list: Held, given: AbortSignal) {
  const to = new URL(rest.dataset["rest"] ?? "", location.href);
  to.searchParams.set("after", String(list.after));
  // After the covers and whatever is pressed meanwhile, on a line that is short of room.
  const answer = await fetch(to, { signal: given, priority: "low", headers: { "datastar-request": "true" } });
  if (!answer.ok || !answer.body) throw new Error(`${answer.status}`);
  const words = answer.body.pipeThrough(new TextDecoderStream()).getReader();
  const template = document.createElement("template");
  const turn = paced();
  let text = "";
  const put = async (part: string) => {
    await turn();
    given.throwIfAborted();
    template.innerHTML = part;
    for (const one of [...template.content.children].filter(isPart)) {
      const short = one.childElementCount < (list.parts[0]?.childElementCount ?? 0);
      list.parts.push(one);
      list.after += one.childElementCount;
      rest.append(one);
      if (short) {
        one.style.contentVisibility = "visible";
        one.style.setProperty("--part", high(one));
        one.style.contentVisibility = "";
      }
    }
  };
  for (;;) {
    const { done, value } = await words.read();
    const parts = (text += value ?? "").split(BETWEEN);
    text = done ? "" : parts.pop() ?? "";
    for (const part of parts) if (part.trim()) await put(part);
    if (done) break;
  }
  list.whole = true;
}

/** Puts back a list that was kept: a box for each part, then what is in sight, and what is not a part to a frame. */
function restore(rest: HTMLElement, list: Held, y: number) {
  // The tiles of a wide window are all in one grid, where a box has no height to give.
  if (!matchMedia("(max-width: 720px)").matches) {
    rest.replaceChildren(...list.parts);
    scrollTo(0, y);
    return async () => {};
  }
  const places = list.parts.map((part) => {
    const box = document.createElement("div");
    box.className = "part waits";
    const own = part.style.getPropertyValue("--part");
    if (own) box.style.setProperty("--part", own);
    return { box, part };
  });
  rest.replaceChildren(...places.map(({ box }) => box));
  scrollTo(0, y);
  const away = ({ box }: { box: HTMLElement }) => {
    const { top, bottom } = box.getBoundingClientRect();
    return Math.max(0, top - innerHeight, -bottom);
  };
  const order = places.map((place) => ({ ...place, away: away(place) })).sort((a, b) => a.away - b.away);
  const seen = order.filter((place) => place.away === 0);
  for (const { box, part } of seen) box.replaceWith(part);
  return async (given: AbortSignal) => {
    const turn = paced();
    await frame();
    for (const { box, part } of order.slice(seen.length)) {
      await turn();
      if (given.aborted) return;
      box.replaceWith(part);
    }
  };
}

let filling: AbortController | undefined;
let filled: HTMLElement | undefined;
/** The list that a page gone back to had, and what puts the parts out of sight back in it. */
let returned: { list: Held; back: (given: AbortSignal) => Promise<void> } | undefined;

/** Goes on with the list of the page that is shown, where it has more to it. */
async function follow() {
  const rest = restOf();
  if (!rest || rest === filled) return;
  filled = rest;
  filling?.abort();
  filling = new AbortController();
  const { signal } = filling, at = here(), again = returned;
  returned = undefined;
  // Only while a page is put on this one, or what answers a press in the list would be passed over too.
  rest.removeAttribute("data-ignore-morph");
  const list = again?.list ?? { parts: [], after: Number(rest.dataset["after"]), whole: false };
  lists.delete(at);
  lists.set(at, list);
  for (const old of [...lists.keys()].slice(0, -KEPT)) lists.delete(old);
  measure(rest);
  try {
    await again?.back(signal);
    if (!list.whole) await fill(rest, list, signal);
  } catch (e) {
    if (!signal.aborted) { rest.dataset["failed"] = ""; console.warn("the rest of the list", e); }
  }
}

/** Has askamastar leave the rest of a list out of the pages it keeps, and out of what it compares. */
function holding(body: HTMLElement & Askamastar) {
  const { store, put, recall } = body;
  body.store = () => {
    const rest = restOf();
    if (!rest) return store();
    const doc = document.implementation, make = doc.createHTMLDocument;
    const shallow = (to: Document, from: Node): Node => {
      const copy = Document.prototype.importNode.call(to, from, false);
      if (from !== rest) for (const child of from.childNodes) copy.appendChild(child.contains(rest) ? shallow(to, child) : Document.prototype.importNode.call(to, child, true));
      return copy;
    };
    doc.createHTMLDocument = (title) => {
      const to = make.call(doc, title);
      Object.defineProperty(to, "importNode", { value: (from: Node) => shallow(to, from) });
      return to;
    };
    try { store(); } finally { Reflect.deleteProperty(doc, "createHTMLDocument"); }
  };
  body.put = (elements) => {
    const to = / data-at="([^"]*)"/.exec(elements)?.[1]?.replaceAll("&#38;", "&"), rest = restOf();
    if (rest && to !== here()) { filling?.abort(); rest.remove(); }
    rest?.setAttribute("data-ignore-morph", "");
    put(elements);
    rest?.removeAttribute("data-ignore-morph");
  };
  body.recall = (at) => {
    recall(at);
    const rest = restOf(), list = lists.get(here());
    const y: unknown = history.state?.y;
    if (rest && list?.parts.length) { body.old = body.old.filter((one) => one !== rest); measure(rest); returned = { list, back: restore(rest, list, typeof y === "number" ? y : 0) }; }
    void follow();
  };
}

const start = () => {
  const { body } = document;
  if (!isAskamastar(body)) return void setTimeout(start, 20);
  holding(body);
  new MutationObserver(() => void follow()).observe(document.documentElement, { attributes: true, subtree: true, attributeFilter: ["data-at", "data-rest"] });
  void follow();
};
start();
