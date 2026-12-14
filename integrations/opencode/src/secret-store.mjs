const SERVICE = "AInbox.OpenCode";
const PURPOSES = new Set(["publisher-token", "callback-key"]);

export class SecretStoreUnavailable extends Error {
  constructor() {
    // Native errors can contain credential contents. Do not retain their cause/message.
    super("AInbox protected credential store is unavailable");
    this.name = "SecretStoreUnavailable";
    this.code = "AINBOX_SECRET_STORE_UNAVAILABLE";
  }
}

/** No fallback to plugin JSON, environment, keyutils or automatic registration. */
export async function openSecretStore(profileId, purpose, {
  platform = process.platform,
  loadKeyring = () => import("@napi-rs/keyring"),
} = {}) {
  if (typeof profileId !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(profileId) || !PURPOSES.has(purpose)) {
    throw new TypeError("Invalid AInbox credential reference");
  }
  if (!["win32", "darwin", "linux"].includes(platform)) {
    throw new SecretStoreUnavailable();
  }
  let entry;
  try {
    const { AsyncEntry } = await loadKeyring();
    entry = new AsyncEntry(SERVICE, `${profileId}:${purpose}`,
      platform === "linux" ? { linux: { store: "secret-service" } } : undefined);
  } catch {
    throw new SecretStoreUnavailable();
  }
  const guarded = async (operation) => {
    try { return await operation(); }
    catch { throw new SecretStoreUnavailable(); }
  };
  return Object.freeze({
    // null means absent; errors mean inaccessible, never absent.
    read: () => guarded(() => entry.getPassword()),
    write: async (secret) => {
      if (typeof secret !== "string" || secret.length === 0) {
        throw new TypeError("AInbox credential must be a nonempty string");
      }
      await guarded(() => entry.setPassword(secret));
    },
    remove: () => guarded(() => entry.deleteCredential()),
  });
}
