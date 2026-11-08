import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { registerPinnedTransport } from "./api/transport";
import { defaultSecretStore } from "./auth/vault";
import { KeystoreSecretStore, isNativeAndroid, pinnedFetch } from "./native/android";
import { AppStore, mockComputer } from "./state/store";
import { defaultKV } from "./state/storage";
import { StoreContext } from "./state/useStore";
import "./styles.css";

// Android app (Capacitor): certificate-pinned HTTPS and Keystore-backed credentials.
// Browser / PWA: no pinning → real computers are refused, the mock still works.
const native = isNativeAndroid();
if (native) registerPinnedTransport((fp) => pinnedFetch(fp));

const store = new AppStore({
  kv: defaultKV(),
  secrets: native ? new KeystoreSecretStore() : defaultSecretStore(),
  platform: native ? "android" : "web",
});

// No background connection is assumed: stop when hidden, re-validate when visible / back online.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") store.stop();
  else void store.connect();
});
window.addEventListener("online", () => void store.connect());
void store.connect();

// Demo only: advance the mock computer's fabricated work while a mock computer is selected.
setInterval(() => {
  if (store.selected?.mock && document.visibilityState === "visible") mockComputer().tick();
}, 3000);

if (!native && "serviceWorker" in navigator && import.meta.env.PROD) void navigator.serviceWorker.register("/sw.js");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <StoreContext.Provider value={store}>
      <App />
    </StoreContext.Provider>
  </StrictMode>,
);
