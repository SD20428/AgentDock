// Render smoke test: every screen renders against the mock computer without throwing.
// (No browser in CI/WSL; this does not replace a real-device check.)
import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { App, NavContext, Screen, type Route } from "./App";
import { MemorySecretStore } from "./auth/vault";
import { AppStore, mockComputer } from "./state/store";
import { MemoryKV } from "./state/storage";
import { StoreContext } from "./state/useStore";

describe("screens render", async () => {
  const store = new AppStore({ kv: new MemoryKV(), secrets: new MemorySecretStore(), waitSecs: 0, sleep: () => new Promise((r) => setTimeout(r, 0)) });
  await store.pairMock();
  for (let i = 0; i < 50 && store.getState().conn.status !== "online"; i++) await new Promise((r) => setTimeout(r, 1));
  await store.loadBoard("proj-web");
  store.stop();
  const m = mockComputer();
  const task = m.tasks.find((t) => t.status === "running" && t.current_run_id)!;
  const run = m.runs.find((r) => r.id === task.current_run_id)!;
  const failedRun = m.runs.find((r) => r.status === "failed")!;
  const nav = { push() {}, back() {}, tab() {} };
  const routes: Route[] = [
    { name: "computers" },
    { name: "projects" },
    { name: "attention" },
    { name: "requests" },
    { name: "project", projectId: "proj-web" },
    { name: "node", projectId: "proj-web", nodeId: task.id },
    { name: "node", projectId: "proj-web", nodeId: run.id },
    { name: "goal", projectId: "proj-web" },
    { name: "start", projectId: "proj-web", parentTaskId: task.id },
    { name: "result", projectId: "proj-web", runId: failedRun.id },
  ];
  for (const r of routes)
    it(`${r.name}${"nodeId" in r ? ` ${r.nodeId}` : ""}`, () => {
      const html = renderToString(
        <StoreContext.Provider value={store}>
          <NavContext.Provider value={nav}>
            <Screen route={r} />
          </NavContext.Provider>
        </StoreContext.Provider>,
      );
      expect(html.length).toBeGreaterThan(20);
    });

  it("app shell labels the mock computer", () => {
    const html = renderToString(
      <StoreContext.Provider value={store}>
        <App />
      </StoreContext.Provider>,
    );
    expect(html).toContain("목업");
    expect(html).toContain("웹 서비스 리뉴얼");
  });
});
