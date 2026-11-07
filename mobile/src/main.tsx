import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { defaultSecretStore } from "./auth/vault";
import { AppStore, mockComputer } from "./state/store";
import { defaultKV } from "./state/storage";
import { StoreContext } from "./state/useStore";
import "./styles.css";

const store = new AppStore({ kv: defaultKV(), secrets: defaultSecretStore() });

// No background connection is assumed: stop when hidden, re-validate when visible / back online.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") store.stop();
  else void store.connect();

// Demo only: advance the mock computer's fabricated work while a mock computer is selected.
setInterval(() => {
  if (store.selected?.mock && document.visibilityState === "visible") mockComputer().tick();
}, 3000);
});
window.addEventListener("online", () => void store.connect());
void store.connect();

if ("serviceWorker" in navigator && import.meta.env.PROD) void navigator.serviceWorker.register("/sw.js");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <StoreContext.Provider value={store}>
      <App />
    </StoreContext.Provider>
  </StrictMode>,
);
