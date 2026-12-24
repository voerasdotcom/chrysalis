const hero = document.querySelector(".hero"), tiles = [...document.querySelectorAll(".tiles button")];

function focusGame(tile, move) {
  hero.dataset.scene = tile.dataset.scene;
  for (const t of tiles) { t.setAttribute("aria-checked", t === tile); t.tabIndex = t === tile ? 0 : -1; }
  if (move) tile.focus({ preventScroll: true });
}
const step = (by, move) => { const now = tiles.findIndex(t => t.getAttribute("aria-checked") === "true"); focusGame(tiles[(now + by + tiles.length) % tiles.length], move); };
for (const t of tiles) {
  t.addEventListener("click", () => focusGame(t));
  t.addEventListener("keydown", e => {
    const by = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (by) { e.preventDefault(); step(by, true); }
  });
}
focusGame(tiles[1]);

// The visitor's own system gets the bright button.
if (/Linux|X11/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent)) {
  const [win, linux] = document.querySelectorAll(".actions .button");
  win.classList.remove("main"); linux.classList.add("main"); win.before(linux);
}

// The page works with a controller too. Browsers report one after its first button press.
let held = {};
function poll() {
  const pad = [...navigator.getGamepads()].find(Boolean);
  if (!pad) return;
  const pressed = i => { const now = !!pad.buttons[i]?.pressed, first = now && !held[i]; held[i] = now; return first; };
  if (pressed(14)) step(-1);
  if (pressed(15)) step(1);
  const stops = [hero, ...document.querySelectorAll("main > section")], at = stops.findLastIndex(s => s.getBoundingClientRect().top < 100);
  if (pressed(4)) stops[Math.max(at - 1, 0)].scrollIntoView();
  if (pressed(5)) stops[Math.min(at + 1, stops.length - 1)].scrollIntoView();
  if (pressed(0)) document.querySelector(".actions .main").click();
  requestAnimationFrame(poll);
}
addEventListener("gamepadconnected", () => { document.querySelector(".hints").hidden = false; held = { 0: true, 4: true, 5: true, 14: true, 15: true }; poll(); });
