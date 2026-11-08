import type { CapacitorConfig } from "@capacitor/cli";

// Android shell around the same web build (dist/). Requests to the computer go through the
// PinnedHttp native plugin, so no CapacitorHttp / CORS settings are needed.
const config: CapacitorConfig = {
  appId: "dev.agentdock.mobile",
  appName: "AgentDock",
  webDir: "dist",
  android: {
    allowMixedContent: false,
    webContentsDebuggingEnabled: false,
  },
};

export default config;
