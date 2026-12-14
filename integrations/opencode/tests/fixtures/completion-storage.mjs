// Test-only adapter; production uses public ctx.storage, not files or OpenCode's DB.
import { readFile, writeFile, rename } from "node:fs/promises";

export function fileStorage(path) {
  return {
    async get(key) {
      try { return JSON.parse(await readFile(path, "utf8"))[key]; }
      catch (error) { if (error.code === "ENOENT") return undefined; throw error; }
    },
    async set(key, state) {
      await writeFile(`${path}.next`, JSON.stringify({ [key]: state }), { encoding: "utf8", flag: "w" });
      await rename(`${path}.next`, path);
    },
  };
}
