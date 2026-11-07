// GUI end-to-end check for the real AgentDock window through the WebView2
// DevTools protocol. Start the app with
//   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333
// then run: node scripts/e2e-cdp.mjs [screenshotDir]
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const PORT = process.env.CDP_PORT ?? "9333";
const OUT = process.argv[2] ?? "e2e-screens";
mkdirSync(OUT, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
function check(name, ok, detail = "") {
  results.push({ name, ok: !!ok, detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? "  — " + detail : ""}`);
}

async function connect() {
  for (let i = 0; i < 60; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
      const page = list.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch {}
    await sleep(500);
  }
  throw new Error("no CDP target");
}

const ws = new WebSocket(await connect());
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
async function shot(name) {
  const r = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(OUT, `${name}.png`), Buffer.from(r.result.data, "base64"));
}
async function waitFor(desc, expr, timeout = 30000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeout) {
    if (await ev(expr)) return true;
    await sleep(200);
  }
  check(`wait: ${desc}`, false, "timeout");
  return false;
}
// All core calls go through the GUI's generic `rpc` command to the Session Supervisor.
const invoke = (method, params = {}) =>
  ev(`window.__TAURI_INTERNALS__.invoke('rpc', ${JSON.stringify({ method, params })})`);
const tauri = (cmd, args = {}) => ev(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`);
const nav = (id) => ev(`document.querySelector('[data-nav="${id}"]').click()`);
// Set a React controlled input/select value.
const setField = (selector, value) =>
  ev(`(() => { const el = document.querySelector(${JSON.stringify(selector)});
    const proto = el.tagName === 'SELECT' ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true })); return true; })()`);
const submitNew = async (command, shellKey = "powershell") => {
  await waitFor("shell list loaded", `document.querySelectorAll('[data-testid="new-session-form"] select[name="shell"] option').length > 0`);
  await waitFor("submit enabled", `!document.querySelector('[data-testid="new-session-form"] button[type="submit"]').disabled`);
  await setField('[data-testid="new-session-form"] select[name="shell"]', shellKey);
  await setField('[data-testid="new-session-form"] input[name="command"]', command);
  await ev(`document.querySelector('[data-testid="new-session-form"] button[type="submit"]').click()`);
};
const latestId = () => invoke("list_sessions").then((l) => l[0]?.id);
const stateOf = (id) => invoke("get_session", { id }).then((s) => s?.state);

await send("Page.enable");
await send("Runtime.enable");
await waitFor("app rendered", `!!document.querySelector('[data-page-title]')`);
await waitFor("supervisor connected", `!!document.querySelector('[data-supervisor="connected"]')`, 30000);
const sup = await tauri("supervisor_status");
check("Supervisor: GUI connected to separate supervisor process", sup.connected && sup.pid > 0, JSON.stringify(sup));

// ---------- Phase 0 ----------
check("GUI: title is Dashboard", (await ev(`document.querySelector('[data-page-title]').textContent`)) === "Dashboard");
const navs = await ev(`[...document.querySelectorAll('[data-nav]')].map(e => e.dataset.nav).join(',')`);
check("GUI: sidebar items", navs === "dashboard,projects,sessions,agents,training,system,events,settings", navs);
const info = await invoke("app_info");
check("IPC: app_info round trip (GUI -> supervisor)", info?.name === "AgentDock" && info.event_schema_version === "1.0" && info.supervisor_pid === sup.pid, JSON.stringify(info));
check("SQLite initialised", info?.db_version === "1");
await shot("01-dashboard-empty");

for (const p of ["projects", "sessions", "agents", "training", "system", "events", "settings"]) {
  await nav(p);
  await sleep(150);
  const ok = await ev(`document.querySelector('[data-page]').dataset.page === '${p}'`);
  check(`GUI: page ${p} renders`, ok);
  if (p === "agents") check("GUI: agents page shows hooks state", await ev(`!!document.querySelector('[data-hooks-state]')`));
}
await nav("system");
await waitFor("resource sample shown", `!document.querySelector('[data-gauge="CPU (시스템 전체)"]').innerText.includes('—')`, 10000);
await shot("02-system-monitor");
await nav("dashboard");

// ---------- TC-01 / Test 2: hidden terminal monitoring ----------
await submitNew(`1..8 | ForEach-Object { Write-Output "step $_ of 8"; Start-Sleep -Milliseconds 700 }; Write-Output 'job-finished'`);
await waitFor("session created", `document.querySelectorAll('[data-section="active-sessions"] [data-session-id]').length >= 1`);
const s1 = await latestId();
await waitFor("indeterminate ring while running", `document.querySelector('[data-session-id="${s1}"] [data-ring]')?.dataset.ring === 'indeterminate'`);
check("Ring: indeterminate (no fake %) while running", !(await ev(`document.querySelector('[data-session-id="${s1}"]').innerText.includes('%')`)));
await shot("03-dashboard-running");
// open detail, show terminal, then hide it
await ev(`document.querySelector('[data-session-id="${s1}"]').click()`);
await waitFor("detail open", `!!document.querySelector('[data-session-detail="${s1}"]')`);
await waitFor("terminal attached", `!!document.querySelector('[data-terminal="${s1}"] .xterm-rows')`, 15000);
await waitFor("terminal shows output", `document.querySelector('[data-terminal="${s1}"] .xterm-rows').innerText.includes('step')`, 15000);
await shot("04-session-terminal-visible");
await ev(`document.querySelector('[data-action="toggle-terminal"]').click()`);
check("Terminal panel hidden", await waitFor("hidden", `!!document.querySelector('[data-terminal-hidden]')`));
check("Process still running after hide", (await stateOf(s1)) === "RUNNING" || (await stateOf(s1)) === "IDLE");
await nav("dashboard");
await waitFor("completed on dashboard (terminal hidden)", `document.querySelector('[data-session-id="${s1}"] [data-ring]')?.dataset.ring === 'terminal'`, 30000);
const s1snap = await invoke("get_session", { id: s1 });
check("TC-01: completion detected with panel hidden", s1snap.state === "COMPLETED" && s1snap.exit_code === 0 && s1snap.last_activity === "job-finished", `${s1snap.state} exit=${s1snap.exit_code} last=${s1snap.last_activity}`);
check("Dashboard card shows 완료 state", await ev(`document.querySelector('[data-session-id="${s1}"] [data-state]').dataset.state === 'COMPLETED'`));
await shot("05-dashboard-completed");

// ---------- Test 4 / TC-06: failure ----------
await submitNew(`Write-Output 'going to fail'; exit 7`);
await sleep(300);
const s2 = await latestId();
await waitFor("failed state", `document.querySelector('[data-session-id="${s2}"] [data-state]')?.dataset.state === 'FAILED'`, 30000);
const s2snap = await invoke("get_session", { id: s2 });
check("TC-06: FAILED with exit code 7", s2snap.state === "FAILED" && s2snap.exit_code === 7);
check("Card shows exit 7", await ev(`document.querySelector('[data-session-id="${s2}"]').innerText.includes('exit 7')`));

// ---------- TC-02 / Test 3: 5+ concurrent sessions (PowerShell, CMD, WSL) ----------
const shells = await invoke("list_shells");
const wsl = shells.find((s) => s.shell.type === "wsl" && s.available);
const multi = [
  { shell: { type: "powershell" }, command: "Start-Sleep -Seconds 3; Write-Output 'multi-ps-1'" },
  { shell: { type: "powershell" }, command: "Start-Sleep -Seconds 2; Write-Output 'multi-ps-2'; exit 2" },
  { shell: { type: "cmd" }, command: "ping -n 3 127.0.0.1 >nul & echo multi-cmd-1" },
  { shell: { type: "cmd" }, command: "echo multi-cmd-2 & exit /b 9" },
  { shell: { type: "powershell" }, command: "Start-Sleep -Seconds 4; Write-Output 'multi-ps-3'" },
];
if (wsl) multi.push({ shell: wsl.shell, command: "sleep 2; echo multi-wsl-1" });
const ids = [];
for (const m of multi) ids.push((await invoke("create_session", { spec: { ...m, name: m.command.slice(-12) } })).id);
await sleep(800);
const activeCards = await ev(`document.querySelectorAll('[data-section="active-sessions"] [data-session-id]').length`);
check(`TC-02: ${multi.length} concurrent sessions shown`, activeCards >= multi.length - 1, `active cards=${activeCards}`);
await shot("06-dashboard-multi");
const t0 = Date.now();
while (Date.now() - t0 < 60000) {
  const snaps = await Promise.all(ids.map((id) => invoke("get_session", { id })));
  if (snaps.every((s) => !s.live)) break;
  await sleep(300);
}
const snaps = await Promise.all(ids.map((id) => invoke("get_session", { id })));
const expectCodes = [0, 2, 0, 9, 0, wsl ? 0 : undefined].slice(0, multi.length);
snaps.forEach((s, i) => {
  const exp = expectCodes[i] === 0 ? "COMPLETED" : "FAILED";
  check(`TC-02: session ${i + 1} (${s.shell_label}) independent state`, s.state === exp && s.exit_code === expectCodes[i], `${s.state} exit=${s.exit_code}`);
});
const outputs = await Promise.all(ids.map((id) => invoke("session_output_text", { id })));
const markers = ["multi-ps-1", "multi-ps-2", "multi-cmd-1", "multi-cmd-2", "multi-ps-3", "multi-wsl-1"].slice(0, multi.length);
const isolated = outputs.every((o, i) => o.includes(markers[i]) && markers.every((m, j) => j === i || !o.includes(m)));
check("TC-02: logs not mixed between sessions", isolated);
if (!wsl) check("WSL session", false, "WSL not available — not verified");
await shot("07-dashboard-multi-done");

// ---------- Test 7: stability (heavy output + rapid page switching) ----------
const heavy = (await invoke("create_session", { spec: { shell: { type: "powershell" }, command: "1..30000 | ForEach-Object { \"heavy line $_ ......................................................\" }; Write-Output 'heavy-done'" } })).id;
await nav("sessions");
await ev(`document.querySelector('[data-session-item="${heavy}"]').click()`);
const pages = ["dashboard", "sessions", "system", "events", "projects", "sessions"];
const lat = [];
let i = 0;
const tStab = Date.now();
while (Date.now() - tStab < 60000) {
  const a = Date.now();
  await nav(pages[i++ % pages.length]);
  await ev(`new Promise(r => requestAnimationFrame(() => r(1)))`);
  lat.push(Date.now() - a);
  const s = await invoke("get_session", { id: heavy });
  if (!s.live && i > 12) break;
  await sleep(50);
}
const hs = await invoke("get_session", { id: heavy });
lat.sort((a, b) => a - b);
const p95 = lat[Math.floor(lat.length * 0.95)];
check("Test 7: heavy session completed during UI switching", hs.state === "COMPLETED" && hs.last_activity === "heavy-done", `bytes=${hs.output_bytes}`);
check("Test 7: GUI responsive (page switch + frame p95 < 1000ms)", p95 < 1000, `switches=${lat.length} p95=${p95}ms max=${lat[lat.length - 1]}ms`);

// ---------- Event storage ----------
const evs = await invoke("list_events", { session_id: s1, limit: 50 });
check("Events stored in SQLite for session", evs.map((e) => e.event_type).reverse().join(",") === "session.started,process.started,process.exited");
const dup = { ...evs[0] };
check("Duplicate event ignored on ingest", (await invoke("ingest_event", { json: JSON.stringify(dup) })) === "duplicate");
let invalidRejected = false;
try {
  await invoke("ingest_event", { json: '{"schema_version":"1.0"}' });
} catch {
  invalidRejected = true;
}
check("Invalid event rejected without crash", invalidRejected);

// ---------- Projects ----------
await nav("projects");
const repo = process.cwd();
await setField('[data-testid="project-form"] input[name="name"]', "AgentDock repo");
await setField('[data-testid="project-form"] input[name="path"]', repo);
await ev(`document.querySelector('[data-testid="project-form"] button[type="submit"]').click()`);
await waitFor("project card", `document.querySelectorAll('[data-project-id]').length >= 1`, 10000);
const projs = await invoke("list_projects");
const proj = projs.find((p) => p.path === repo);
check("Project registered with git info", !!proj && !!proj.git?.branch, JSON.stringify(proj?.git));
const ps = (await invoke("create_session", { spec: { shell: { type: "powershell" }, command: "Write-Output 'in-project'", project_id: proj.id, cwd: repo } })).id;
await sleep(2500);
const projEvents = await invoke("list_events", { project_id: proj.id, limit: 20 });
check("Project-scoped events", projEvents.length >= 3 && projEvents.every((e) => e.project_id === proj.id));
await ev(`document.querySelector('[data-project-id="${proj.id}"]').click()`);
await sleep(400);
await shot("08-projects");
check("Project unregister keeps folder", (await invoke("unregister_project", { id: proj.id })) === true);

// ---------- Phase 4: training JSONL (TC-05) ----------
const script = join(repo, "src-tauri", "tests", "support", "training_jsonl_writer.py");
const tr = (await invoke("create_session", { spec: { shell: { type: "powershell" }, name: "training-test-50", command: `& py '${script}' --epochs 50 --delay 0.12`, adapter: "training_jsonl" } })).id;
await nav("dashboard");
await waitFor("determinate ring with real %", `document.querySelector('[data-session-id="${tr}"] [data-ring]')?.dataset.ring === 'determinate'`, 30000);
const pctText = await ev(`document.querySelector('[data-session-id="${tr}"] [data-ring]').innerText`);
check("TC-05: determinate ring shows real progress", /[0-9]+%/.test(pctText), pctText);
await shot("11-dashboard-training");
await nav("training");
await waitFor("training chart", `document.querySelectorAll('[data-chart="loss"] polyline').length >= 1`, 30000);
await shot("12-training-running");
await waitFor("training completed", `(async () => (await window.__TAURI_INTERNALS__.invoke('rpc', {method:'get_session', params:{id:'${tr}'}})).state === 'COMPLETED')()`, 60000);
const trs = await invoke("get_session", { id: tr });
const hist = await invoke("training_metrics", { session_id: tr });
check("TC-05: 50 epochs tracked, progress 100%, loss decreasing", trs.progress === 1 && hist.length === 50 && hist[0].loss > hist[49].loss, `progress=${trs.progress} points=${hist.length}`);
await sleep(2500);
await shot("13-training-done");

// ---------- Phase 3: Codex JSONL (TC-04, recorded fixture) ----------
const fx = join(repo, "src-tauri", "tests", "fixtures", "codex-exec.jsonl");
const cx = (await invoke("create_session", { spec: { shell: { type: "powershell" }, name: "codex-fixture", command: `Get-Content -Encoding UTF8 '${fx}'`, adapter: "codex_jsonl" } })).id;
await waitFor("codex done", `(async () => !(await window.__TAURI_INTERNALS__.invoke('rpc', {method:'get_session', params:{id:'${cx}'}})).live)()`, 30000);
const cxs = await invoke("get_session", { id: cx });
check("TC-04: Codex JSONL parsed (tools, plan, no fake %)", cxs.tool_calls === 3 && cxs.plan?.total === 2 && cxs.progress === null, JSON.stringify({ tools: cxs.tool_calls, plan: cxs.plan }));
await nav("agents");
await waitFor("codex in agents list", `!!document.querySelector('[data-agent-list] [data-session-id="${cx}"]')`);
await ev(`document.querySelector('[data-agent-list] [data-session-id="${cx}"]').click()`);
await waitFor("codex timeline", `document.querySelector('[data-agent-timeline="${cx}"]')?.innerText.includes('agent.tool.completed')`);
await shot("14-agents-codex");

// ---------- Notifications ----------
await nav("dashboard");
await waitFor("unread notifications", `Number(document.querySelector('[data-unread]')?.dataset.unread ?? 0) > 0`, 15000);
await ev(`document.querySelector('[data-action="notifications"]').click()`);
await sleep(300);
const notesText = await ev(`document.querySelector('[data-notification-list]').innerText`);
check("Notifications: failure + completion listed in-app", notesText.includes("작업 실패") && notesText.includes("작업 완료"), notesText.slice(0, 120));
await shot("15-notifications");
await ev(`document.querySelector('[data-action="notifications"]').click()`);

await nav("events");
await sleep(400);
await shot("09-event-history");
await nav("dashboard");
await sleep(300);
await shot("10-dashboard-final");

writeFileSync(join(OUT, "results.json"), JSON.stringify(results, null, 2));
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
ws.close();
process.exit(failed.length ? 1 : 0);
