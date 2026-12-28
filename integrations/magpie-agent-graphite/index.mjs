// Magpie plugin-host entry for Graphite.
//
// Magpie expands `~` in the agent descriptor paths itself. Graphite reads its
// config from `%APPDATA%\graphite` on Windows and `~/.config/graphite` on
// Linux/macOS, so on Windows this host module keeps a stable junction at
// `~/.config/graphite` pointing at the real Windows config directory.

import fs from "node:fs";
import path from "node:path";

function samePath(left, right) {
  return path.resolve(left).toLowerCase() === path.resolve(right).toLowerCase();
}

export function ensureStableConfigDir(env = process.env, platform = process.platform) {
  if (platform !== "win32") return null;
  const home = env.USERPROFILE || env.HOME;
  if (!home) return null;
  const link = path.join(home, ".config", "graphite");
  const target = path.join(
    env.APPDATA || path.join(home, "AppData", "Roaming"),
    "graphite",
  );
  fs.mkdirSync(target, { recursive: true });
  fs.mkdirSync(path.dirname(link), { recursive: true });
  try {
    const stat = fs.lstatSync(link);
    if (stat.isSymbolicLink() && samePath(fs.realpathSync(link), target)) {
      return link;
    }
    // Never overwrite a real directory or a link pointing elsewhere.
    return link;
  } catch {
    // Missing link: create it.
  }
  try {
    fs.symlinkSync(target, link, "junction");
  } catch (error) {
    console.error(
      `[magpie-agent-graphite] cannot create ${link} -> ${target}: ${error.message}`,
    );
  }
  return link;
}

export async function runPlugin(_input, _options, env = process.env) {
  ensureStableConfigDir(env);
  return {};
}

export default {
  id: "graphite-agent",
  server: runPlugin,
};
