// The page side of the browser tests: stands in for the display's clocks and for Datastar, runs one scenario and
// writes what it saw into #kit-result as JSON, which the browser's --dump-dom hands back to the test.
//
// `performance.now()` and `requestAnimationFrame` are the test's: the clock moves only when a frame is stepped, so
// what the mover draws is the same on every run and on any machine. Frames are 10ms apart.
(() => {
  let clock = 0;
  const queued = [];
  performance.now = () => clock;
  window.requestAnimationFrame = (frame) => queued.push(frame);

  const settle = () => new Promise((done) => setTimeout(done));
  // Datastar evaluates a `data-init` expression with `el`, the element it sits on: the body's installs the mover, each
  // transfer's starts it.
  const init = (el, attr) => Function("el", el.getAttribute(attr))(el);
  const kit = {
    init,
    settle,
    transfer: (id) => document.getElementById(id),
    value: (t) => t.querySelector("progress").value,
    done: (t) => t.querySelector("[data-kit-done]").textContent,
    // A reading, as a page's script sets one: the attributes the mover listens for, then a turn for it to hear them.
    read: async (t, reading) => {
      for (const [key, value] of Object.entries(reading)) t.dataset[key] = String(value);
      await settle();
    },
    // `ms` of frames, calling `each` after every one.
    frames: async (ms, each) => {
      for (const end = clock + ms; clock < end; ) {
        clock += 10;
        for (const frame of queued.splice(0)) frame(clock);
        each?.();
      }
      await settle();
    },
    now: () => clock,
  };

  const out = document.getElementById("kit-result");
  (async () => {
    init(document.body, "data-init__kit");
    for (const t of document.querySelectorAll("[data-kit-transfer]")) init(t, "data-init");
    // The mover's first draw waits for a task, as it does on a page.
    await settle();
    return window.kitScenario(kit);
  })().then(
    (seen) => (out.textContent = JSON.stringify(seen)),
    (error) => (out.textContent = JSON.stringify({ error: String(error?.stack ?? error) })),
  );
})();
