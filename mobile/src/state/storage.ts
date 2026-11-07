// Non-secret local persistence (registered computers, cached snapshots, pending requests, drafts).
// Secrets live in auth/vault.ts, never here.

export interface KeyValue {
  get<T>(key: string): T | null;
  set(key: string, value: unknown): void;
  delete(key: string): void;
  keys(prefix: string): string[];
}

export class MemoryKV implements KeyValue {
  readonly m = new Map<string, string>();
  get<T>(k: string): T | null {
    const v = this.m.get(k);
    return v === undefined ? null : (JSON.parse(v) as T);
  }
  set(k: string, v: unknown) {
    this.m.set(k, JSON.stringify(v));
  }
  delete(k: string) {
    this.m.delete(k);
  }
  keys(prefix: string) {
    return [...this.m.keys()].filter((k) => k.startsWith(prefix));
  }
}

export class LocalStorageKV implements KeyValue {
  constructor(private readonly ns = "agentdock.m.") {}
  get<T>(k: string): T | null {
    try {
      const v = localStorage.getItem(this.ns + k);
      return v === null ? null : (JSON.parse(v) as T);
    } catch {
      return null;
    }
  }
  set(k: string, v: unknown) {
    try {
      localStorage.setItem(this.ns + k, JSON.stringify(v));
    } catch {
      /* quota / private mode: cache is best effort */
    }
  }
  delete(k: string) {
    try {
      localStorage.removeItem(this.ns + k);
    } catch {
      /* ignore */
    }
  }
  keys(prefix: string) {
    const out: string[] = [];
    try {
      for (let i = 0; i < localStorage.length; i++) {
        const k = localStorage.key(i);
        if (k?.startsWith(this.ns + prefix)) out.push(k.slice(this.ns.length));
      }
    } catch {
      /* ignore */
    }
    return out;
  }
}

export function defaultKV(): KeyValue {
  return typeof localStorage !== "undefined" ? new LocalStorageKV() : new MemoryKV();
}
