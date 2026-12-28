import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import graphite, { connect } from "../graphite.agent.mjs";
import { ensureStableConfigDir } from "../index.mjs";

test("connect returns the Graphite openai-compatible gateway fields", () => {
  const values = connect({ gateway: { v1: "http://127.0.0.1:3425/v1/" } });
  assert.deepEqual(values, {
    "ai.provider": "openai-compatible",
    "ai.api": "openai-completions",
    "ai.base_url": "http://127.0.0.1:3425/v1",
  });
  assert.equal(graphite.agent.model, "ai.model");
  assert.equal(graphite.agent.format, "json");
  assert.throws(() => connect({ gateway: {} }), /gateway URL is missing/);
});

test("Windows host creates a stable config junction", () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "graphite-magpie-"));
  try {
    const env = { USERPROFILE: temp, APPDATA: path.join(temp, "Roaming") };
    const link = ensureStableConfigDir(env, "win32");
    assert.equal(link, path.join(temp, ".config", "graphite"));
    const target = path.join(temp, "Roaming", "graphite");
    assert.ok(fs.existsSync(target));
    assert.ok(fs.lstatSync(link).isSymbolicLink());
    assert.equal(fs.realpathSync(link), fs.realpathSync(target));
    // Calling again is idempotent.
    assert.equal(ensureStableConfigDir(env, "win32"), link);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});

test("non-Windows host leaves the existing config path alone", () => {
  assert.equal(ensureStableConfigDir({}, "linux"), null);
});
