// Event -> UI display latency under load, measured inside the real AgentDock window
// (WebView2 DevTools). Start the app with
//   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333
// then: node scripts/perf-cdp.mjs [samples] [loadSessions]
// Each sample: the page sends a Claude PreToolUse hook (GUI -> supervisor RPC), the
// supervisor stores + publishes it, the GUI store updates and renders; the time until
// the marker text is visible on the session's dashboard card is recorded.
const PORT = process.env.CDP_PORT ?? "9333";
const SAMPLES = Number(process.argv[2] ?? 60);
const LOAD = Number(process.argv[3] ?? 5);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const list = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let seq = 0;
const pending = new Map();
ws.addEventListener("message", (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  }
});
const send = (method, params = {}) =>
  new Promise((resolve) => {
    const id = ++seq;
    pending.set(id, resolve);
    ws.send(JSON.stringify({ id, method, params }));
  });
async function ev(expression) {
  const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.result?.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails).slice(0, 400));
  return r.result?.result?.value;
}
const invoke = (method, params = {}) =>
  ev(`window.__TAURI_INTERNALS__.invoke('rpc', ${JSON.stringify({ method, params })})`);

await ev(`document.querySelector('[data-nav="dashboard"]').click()`);
const SID = `perf-${Date.now()}`;
const hook = (name, extra = {}) => ({ source: "claude", payload: { hook_event_name: name, session_id: SID, cwd: "C:\\perf", ...extra } });
await invoke("ingest_hook", hook("SessionStart", { source: "startup" }));
await invoke("ingest_hook", hook("UserPromptSubmit", { prompt: "perf" }));
await sleep(1500);

// Load: sessions printing continuously while we measure.
const loadIds = [];
for (let i = 0; i < LOAD; i++) {
  const cmd = `$i=0; while ($true) { $i++; Write-Output "load ${i} line $i ................................................................"; if ($i % 200 -eq 0) { Start-Sleep -Milliseconds 20 } }`;
  loadIds.push((await invoke("create_session", { spec: { shell: { type: "powershell" }, name: `load-${i}`, command: cmd } })).id);
}
await sleep(3000);

const lat = [];
let missing = 0;
for (let n = 0; n < SAMPLES; n++) {
  const marker = `mark-${n}-${Math.random().toString(36).slice(2, 8)}`;
  const r = await ev(`(async () => {
    const card = () => document.querySelector('[data-session-id="claude-${SID}"]');
    const t0 = performance.now();
    window.__TAURI_INTERNALS__.invoke('rpc', { method: 'ingest_hook', params: { source: 'claude', payload: { hook_event_name: 'PreToolUse', session_id: '${SID}', cwd: 'C:\\\\perf', tool_name: 'Bash', tool_input: { command: 'echo ${marker}' } } } });
    while (performance.now() - t0 < 10000) {
      const c = card();
      if (c && c.innerText.includes('${marker}')) return performance.now() - t0;
      await new Promise((res) => requestAnimationFrame(res));
    }
    return -1;
  })()`);
  if (r < 0) missing++;
  else lat.push(r);
  await sleep(150);
}

const outBytes = await Promise.all(loadIds.map((id) => invoke("get_session", { id }).then((s) => s.output_bytes)));
for (const id of loadIds) await invoke("stop_session", { id }).catch(() => {});
await invoke("ingest_hook", hook("SessionEnd", { reason: "other" }));
lat.sort((a, b) => a - b);
const q = (p) => lat[Math.min(lat.length - 1, Math.floor(lat.length * p))];
const res = {
  samples: SAMPLES, displayed: lat.length, missing, load_sessions: LOAD,
  load_output_bytes: outBytes,
  p50_ms: +q(0.5).toFixed(1), p95_ms: +q(0.95).toFixed(1), max_ms: +lat[lat.length - 1].toFixed(1), min_ms: +lat[0].toFixed(1),
};
console.log(JSON.stringify(res, null, 1));
ws.close();
process.exit(res.missing === 0 && res.p95_ms <= 1000 ? 0 : 1);
