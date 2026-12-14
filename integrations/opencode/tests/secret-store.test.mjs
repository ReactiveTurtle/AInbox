import assert from "node:assert/strict";
import { test } from "node:test";
import { openSecretStore, SecretStoreUnavailable } from "../src/secret-store.mjs";

function fixture({ error, constructError } = {}) {
  const records = new Map();
  const constructed = [];
  class AsyncEntry {
    constructor(service, account, options) {
      if (constructError) throw constructError;
      this.key = `${service}/${account}`;
      constructed.push({ service, account, options });
    }
    async getPassword() { if (error) throw error; return records.get(this.key) ?? null; }
    async setPassword(secret) { if (error) throw error; records.set(this.key, secret); }
    async deleteCredential() { if (error) throw error; return records.delete(this.key); }
  }
  return { records, constructed, loadKeyring: async () => ({ AsyncEntry }) };
}

test("absent, saved and deleted credentials remain distinct", async () => {
  const f = fixture();
  const store = await openSecretStore("profile-1", "publisher-token", f);
  assert.equal(await store.read(), null);
  await store.write("fixture-secret");
  const reopened = await openSecretStore("profile-1", "publisher-token", f);
  assert.equal(await reopened.read(), "fixture-secret");
  assert.equal(await reopened.remove(), true);
  assert.equal(await store.read(), null);
  assert.equal(await store.remove(), false);
});

test("profiles and callback/publisher secrets do not share entries", async () => {
  const f = fixture();
  const token = await openSecretStore("one", "publisher-token", f);
  const callback = await openSecretStore("one", "callback-key", f);
  const other = await openSecretStore("two", "publisher-token", f);
  await token.write("publisher-secret");
  await callback.write("callback-secret");
  assert.equal(await token.read(), "publisher-secret");
  assert.equal(await callback.read(), "callback-secret");
  assert.equal(await other.read(), null);
});

test("Linux explicitly requires persistent Secret Service", async () => {
  const f = fixture();
  await openSecretStore("profile", "publisher-token", { ...f, platform: "linux" });
  assert.deepEqual(f.constructed[0].options, { linux: { store: "secret-service" } });
});

test("native read/write/delete errors fail closed and redact diagnostics", async () => {
  const f = fixture({ error: new Error("native-error-including-fixture-secret") });
  const store = await openSecretStore("profile", "publisher-token", f);
  for (const operation of [() => store.read(), () => store.write("fixture-secret"), () => store.remove()]) {
    await assert.rejects(operation, (error) => {
      assert.ok(error instanceof SecretStoreUnavailable);
      assert.equal(error.code, "AINBOX_SECRET_STORE_UNAVAILABLE");
      assert.equal(error.cause, undefined);
      assert.ok(!String(error.stack).includes("fixture-secret"));
      return true;
    });
  }
});

test("addon loading and construction failures are not mistaken for absent credentials", async () => {
  for (const options of [
    { loadKeyring: async () => { throw new Error("fixture-secret"); } },
    fixture({ constructError: new Error("fixture-secret") }),
    { platform: "freebsd", loadKeyring: async () => { throw new Error("must not load"); } },
  ]) {
    await assert.rejects(() => openSecretStore("profile", "publisher-token", options), SecretStoreUnavailable);
  }
});

test("invalid references and empty/non-string values never enter OS store", async () => {
  const f = fixture();
  for (const [profile, purpose] of [[undefined, "publisher-token"], [null, "publisher-token"],
    ["", "publisher-token"], ["a/b", "publisher-token"], ["valid", "unknown"]]) {
    await assert.rejects(() => openSecretStore(profile, purpose, f), TypeError);
  }
  assert.equal(f.constructed.length, 0);
  const store = await openSecretStore("valid", "publisher-token", f);
  for (const secret of ["", null, undefined, {}]) {
    await assert.rejects(() => store.write(secret), TypeError);
  }
  assert.equal(f.records.size, 0);
});
