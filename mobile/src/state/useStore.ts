import { createContext, useContext, useSyncExternalStore } from "react";
import type { AppState, AppStore } from "./store";

export const StoreContext = createContext<AppStore | null>(null);

export function useAppStore(): AppStore {
  const s = useContext(StoreContext);
  if (!s) throw new Error("StoreContext missing");
  return s;
}

export function useAppState<T>(select: (s: AppState) => T): T {
  const store = useAppStore();
  const get = () => select(store.getState());
  return useSyncExternalStore(store.subscribe, get, get);
}
