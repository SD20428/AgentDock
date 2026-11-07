// Credential storage for the PWA.
// A browser has no Keychain/Keystore, so: device tokens are encrypted with an AES-GCM key that is
// generated as NON-EXTRACTABLE by WebCrypto and kept in IndexedDB (the key material cannot be read
// by script, only used). This protects against casual copying of the IndexedDB files/backups,
// not against code running in the app's own origin — see docs/PLATFORM.md for the threat model.
// Tokens are never written to localStorage, URLs or logs.

export interface SecretStore {
  get(id: string): Promise<string | null>;
  set(id: string, secret: string): Promise<void>;
  delete(id: string): Promise<void>;
}

export class MemorySecretStore implements SecretStore {
  private m = new Map<string, string>();
  async get(id: string) {
    return this.m.get(id) ?? null;
  }
  async set(id: string, s: string) {
    this.m.set(id, s);
  }
  async delete(id: string) {
    this.m.delete(id);
  }
}

const DB = "agentdock-vault";
const KEYS = "keys";
const SECRETS = "secrets";

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB, 1);
    req.onupgradeneeded = () => {
      req.result.createObjectStore(KEYS);
      req.result.createObjectStore(SECRETS);
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

function tx<T>(db: IDBDatabase, store: string, mode: IDBTransactionMode, fn: (s: IDBObjectStore) => IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    const r = fn(db.transaction(store, mode).objectStore(store));
    r.onsuccess = () => resolve(r.result as T);
    r.onerror = () => reject(r.error);
  });
}

export class IndexedDbSecretStore implements SecretStore {
  private dbP: Promise<IDBDatabase> | null = null;
  private keyP: Promise<CryptoKey> | null = null;

  private db() {
    return (this.dbP ??= openDb());
  }

  private key(): Promise<CryptoKey> {
    return (this.keyP ??= (async () => {
      const db = await this.db();
      const existing = await tx<CryptoKey | undefined>(db, KEYS, "readonly", (s) => s.get("master"));
      if (existing) return existing;
      const k = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
      await tx(db, KEYS, "readwrite", (s) => s.put(k, "master"));
      return k;
    })());
  }

  async get(id: string) {
    const db = await this.db();
    const rec = await tx<{ iv: Uint8Array; data: ArrayBuffer } | undefined>(db, SECRETS, "readonly", (s) => s.get(id));
    if (!rec) return null;
    try {
      const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: rec.iv as BufferSource }, await this.key(), rec.data);
      return new TextDecoder().decode(plain);
    } catch {
      return null; // key lost / data corrupted → treat as not registered
    }
  }

  async set(id: string, secret: string) {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await this.key(), new TextEncoder().encode(secret));
    const db = await this.db();
    await tx(db, SECRETS, "readwrite", (s) => s.put({ iv, data }, id));
  }

  async delete(id: string) {
    const db = await this.db();
    await tx(db, SECRETS, "readwrite", (s) => s.delete(id));
  }
}

export function defaultSecretStore(): SecretStore {
  if (typeof indexedDB !== "undefined" && typeof crypto !== "undefined" && crypto.subtle) return new IndexedDbSecretStore();
  return new MemorySecretStore();
}
