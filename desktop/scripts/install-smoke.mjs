// Smoke test of an installed AgentDock (G9): connect over WebView2 DevTools, check the
// supervisor connection, run one real PowerShell session, print a JSON summary.
const PORT = process.env.CDP_PORT ?? "9333";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let target;
for (let i = 0; i < 80 && !target; i++) {
  try {
    target = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((t) => t.type === "page");
  } catch {}
  if (!target) await sleep(500);
}
if (!target) {
  console.log(JSON.stringify({ ok: false, error: "no CDP target" }));
  process.exit(1);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let seq = 0;
const pending = new Map();
ws.addEventListener("message", (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && pending.has(msg.id)) (pending.get(msg.id)(msg), pending.delete(msg.id));
});
const send = (method, params = {}) =>
  new Promise((res) => {
    const id = ++seq;
    pending.set(id, res);
    ws.send(JSON.stringify({ id, method, params }));
  });
const ev = async (expression) => (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })).result?.result?.value;
const waitFor = async (expr, ms = 30000) => {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) {
    if (await ev(expr)) return true;
    await sleep(250);
  }
  return false;
};
const invoke = (method, params = {}) => ev(`window.__TAURI_INTERNALS__.invoke('rpc', ${JSON.stringify({ method, params })})`);

const out = {};
out.rendered = await waitFor(`!!document.querySelector('[data-page-title]')`);
out.connected = await waitFor(`!!document.querySelector('[data-supervisor="connected"]')`);
out.supervisor = await ev(`window.__TAURI_INTERNALS__.invoke('supervisor_status')`);
const info = await invoke("app_info");
out.version = info?.version;
out.data_dir = info?.data_dir;
const s = await invoke("create_session", { spec: { shell: { type: "powershell" }, command: "Write-Output 'installed-ok'" } });
await waitFor(`(async () => !(await window.__TAURI_INTERNALS__.invoke('rpc', {method:'get_session', params:{id:'${s.id}'}})).live)()`, 30000);
const done = await invoke("get_session", { id: s.id });
out.session = { state: done.state, exit_code: done.exit_code, last_activity: done.last_activity };
out.ok = out.rendered && out.connected && done.state === "COMPLETED" && done.last_activity === "installed-ok";
console.log(JSON.stringify(out));
ws.close();
process.exit(out.ok ? 0 : 1);
