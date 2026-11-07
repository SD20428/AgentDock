// G6 helper: `node g6-cdp.mjs start` creates a long-running session and prints its id;
// `node g6-cdp.mjs check <id> <supervisorPid>` verifies it after a GUI restart.
const PORT = process.env.CDP_PORT ?? "9333";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let target;
for (let i = 0; i < 60 && !target; i++) {
  try {
    target = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((t) => t.type === "page");
  } catch {}
  if (!target) await sleep(500);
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
const results = [];
const check = (name, ok, detail = "") => (results.push(ok), console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? "  — " + detail : ""}`));

await waitFor(`!!document.querySelector('[data-supervisor="connected"]')`);
const [mode, id, supPid] = process.argv.slice(2);
if (mode === "start") {
  const s = await invoke("create_session", { spec: { shell: { type: "powershell" }, name: "keepalive", command: "1..40 | % { Write-Output \"tick $_\"; Start-Sleep -Seconds 1 }; Write-Output 'keepalive-done'" } });
  await sleep(2500);
  console.log(JSON.stringify({ id: s.id, sup: (await ev(`window.__TAURI_INTERNALS__.invoke('supervisor_status')`)).pid }));
} else {
  const sup = await ev(`window.__TAURI_INTERNALS__.invoke('supervisor_status')`);
  check("G6: relaunched GUI reconnects to the same supervisor", String(sup.pid) === supPid, `pid ${sup.pid} (before ${supPid})`);
  const s = await invoke("get_session", { id });
  check("G6: session kept running while the GUI was gone", s.live && ["RUNNING", "IDLE"].includes(s.state), `${s.state} live=${s.live}`);
  const out = await invoke("session_output_text", { id });
  const ticks = (out.match(/tick \d+/g) ?? []).length;
  check("G6: output produced while the GUI was gone is in the scrollback", ticks >= 8, `${ticks} ticks`);
  await ev(`document.querySelector('[data-nav="sessions"]').click()`);
  await sleep(300);
  await ev(`document.querySelector('[data-session-item="${id}"]').click()`);
  check("G6: terminal re-attached with replayed scrollback", await waitFor(`(document.querySelector('[data-terminal="${id}"] .xterm-rows')?.innerText ?? '').includes('tick 1')`, 15000));
  const before = ticks;
  await sleep(3000);
  const later = ((await invoke("session_output_text", { id })).match(/tick \d+/g) ?? []).length;
  check("G6: live output continues after re-attach", later > before, `${before} -> ${later} ticks`);
  check("G6: completes normally", await waitFor(`(async () => (await window.__TAURI_INTERNALS__.invoke('rpc', {method:'get_session', params:{id:'${id}'}})).state === 'COMPLETED')()`, 60000));
}
ws.close();
process.exit(results.every(Boolean) ? 0 : 1);
