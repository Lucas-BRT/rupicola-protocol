// Helpers a web session evaluates in the page: find an element by the kinds of target a plan
// may name, and ask about it.

function pageIsRendered(el) {
  if (!el) return false;
  const tag = el.tagName;
  if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEMPLATE') {
    return false;
  }
  const style = getComputedStyle(el);
  if (style.display === 'none' || style.visibility === 'hidden') return false;
  const box = el.getBoundingClientRect();
  return box.width > 0 && box.height > 0;
}

function pageDepth(el) {
  let depth = 0;
  for (let cur = el.parentElement; cur; cur = cur.parentElement) depth += 1;
  return depth;
}

/** The element a target names: `css=`, `xpath=`, `text=` or `id=`, a selector that starts
 *  with `.`, `#`, `[` or `//`, or the id of an element. */
function pageResolve(target) {
  if (/^css=/.test(target)) return document.querySelector(target.slice(4));
  if (/^xpath=/.test(target) || /^\/\//.test(target)) {
    const path = target.replace(/^xpath=/, '');
    return document.evaluate(path, document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null)
      .singleNodeValue;
  }
  if (/^text=/.test(target)) {
    const wanted = target.slice(5).trim().toLowerCase();
    if (!wanted) return null;
    // Pick the deepest rendered element that holds the text, so a container or hidden node
    // is not picked over its visible label.
    let best = null;
    let bestDepth = -1;
    for (const el of document.querySelectorAll('body *')) {
      if (!pageIsRendered(el)) continue;
      const text = (el.innerText ?? el.textContent ?? '').toLowerCase();
      if (!text.includes(wanted)) continue;
      const depth = pageDepth(el);
      if (depth > bestDepth) {
        best = el;
        bestDepth = depth;
      }
    }
    return best;
  }
  if (/^id=/.test(target)) return document.getElementById(target.slice(3));
  if (/^role=/.test(target)) throw new Error('role selectors are not supported by this backend');
  if (/^[[.#]/.test(target)) return document.querySelector(target);
  return document.getElementById(target);
}

/** Whether the element a target names is on screen. */
function pageVisible(target) {
  return pageIsRendered(pageResolve(target));
}

/** Whether some text is on screen (case-insensitive). */
function pageHasText(text) {
  return (document.body.innerText || '').toLowerCase().includes(String(text).toLowerCase());
}

/** Whether the page has finished loading. */
function pageLoaded() {
  return document.readyState === 'complete';
}

function pageRequire(target) {
  const el = pageResolve(target);
  if (!el) throw new Error("missing target: " + target);
  return el;
}

/** Waits until no view transition runs. A page that was just navigated to starts its own with
 *  its first frame, so the page must show two frames without one. */
function pageWaitForViewTransition(limitMs) {
  return new Promise((resolve) => {
    const started = performance.now();
    let quiet = -1;
    const tick = () => {
      const active = document.getAnimations().some((animation) => {
        const pseudoElement = animation.effect?.pseudoElement;
        return typeof pseudoElement === "string"
          && pseudoElement.startsWith("::view-transition")
          && (animation.playState === "running" || animation.playState === "pending");
      });
      quiet = active ? 0 : quiet + 1;
      if (quiet >= 2 || performance.now() - started > limitMs) {
        resolve(true);
      } else {
        requestAnimationFrame(tick);
      }
    };
    tick();
  });
}

function pageCenter(target) {
  const el = pageRequire(target);
  el.scrollIntoView({ block: "nearest", inline: "nearest" });
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) throw new Error("target has zero size: " + target);
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
}

function pageFocus(target, clearExisting) {
  const el = pageRequire(target);
  el.focus();
  if (clearExisting && "value" in el) {
    el.value = "";
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }
  return true;
}

function pageScroll(target, dx, dy) {
  const el = pageRequire(target);
  const scrolls = (node, size, client, overflow) =>
    node[size] > node[client] && /(auto|scroll)/.test(getComputedStyle(node)[overflow]);
  let box = el;
  while (
    box &&
    box !== document.body &&
    box !== document.documentElement &&
    !(dy !== 0 && scrolls(box, "scrollHeight", "clientHeight", "overflowY")) &&
    !(dx !== 0 && scrolls(box, "scrollWidth", "clientWidth", "overflowX"))
  ) {
    box = box.parentElement;
  }
  if (!box || box === document.body || box === document.documentElement) {
    box = document.scrollingElement;
  }
  box.scrollBy(dx, dy);
  return true;
}

function pageScrollIntoView(target) {
  const el = pageRequire(target);
  el.scrollIntoView({ block: "nearest", inline: "nearest" });
  return true;
}

function pageScrollTo(target, x, y) {
  const el = target ? pageRequire(target) : document.scrollingElement;
  const box = el === document.documentElement ? document.scrollingElement : el;
  box.scrollTo(x ?? box.scrollLeft, y ?? box.scrollHeight);
  return true;
}

function pageSettle(stableFrames, limitMs) {
  return new Promise((resolve) => {
    const started = performance.now();
    let sawAnimation = false;
    let scrolled = false;
    let last = [window.scrollX, window.scrollY];
    let still = 0;
    const onScroll = () => { scrolled = true; };
    addEventListener("scroll", onScroll, true);
    const tick = () => {
      const animationActive = document.getAnimations().some((animation) => {
        const timing = animation.effect?.getComputedTiming();
        const currentTime = animation.currentTime;
        return timing
          && Number.isFinite(timing.endTime)
          && (animation.playState === "running" || animation.playState === "pending")
          && (currentTime === null || timing.endTime > currentTime);
      });
      sawAnimation ||= animationActive;
      const now = [window.scrollX, window.scrollY];
      if (scrolled || now[0] !== last[0] || now[1] !== last[1]) {
        still = 0;
        last = now;
        scrolled = false;
      } else {
        still += 1;
      }
      const maxWaitMs = sawAnimation ? Math.max(limitMs, 1500) : limitMs;
      if ((!animationActive && still >= stableFrames) || performance.now() - started > maxWaitMs) {
        removeEventListener("scroll", onScroll, true);
        resolve(true);
      } else {
        requestAnimationFrame(tick);
      }
    };
    requestAnimationFrame(tick);
  });
}
