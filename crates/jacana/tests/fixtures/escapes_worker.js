// Runs as each kind of worker, which its own URL names.
const kind = location.search.slice(1);
fetch(`http://PRIVATE/${kind}-fetch`, { mode: "no-cors" }).catch(() => {});
try { new WebSocket(`ws://PRIVATE/${kind}-socket`); } catch { /* Not in this browser. */ }
