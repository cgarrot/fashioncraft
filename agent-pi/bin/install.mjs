#!/usr/bin/env node
// install.mjs — writes the launcher for FashionCraft's Pi ACP agent and sets up the isolated Pi
// agent dir (copies models.json, models-store.json and auth.json from ~/.pi/agent and the default
// model of its settings.json, mode 0600; never its packages or extensions).
//
//   node agent-pi/bin/install.mjs [--dir <agent dir>] [--bin <launcher dir>] [--profile <name>]
//                                 [--generic] [--no-logins]
//
// --dir defaults to the app's per-user Pi agent dir (macOS Application Support, Windows
// LOCALAPPDATA, Linux XDG data). The app passes its own FASHIONCRAFT_ACP_DIR, which wins.
// --generic writes a portable launcher that resolves node and pi at run time (no machine paths);
// the committed bin/fashioncraft-acp is that generic launcher.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PKG = path.resolve(HERE, "..");
const ADAPTER = path.join(PKG, "acp", "fashioncraft-acp.mjs");

function usage() {
  return `Usage: node ${path.relative(process.cwd(), fileURLToPath(import.meta.url))} [options]
  --dir <path>      isolated Pi agent dir (FASHIONCRAFT_ACP_DIR); default: the per-user app data dir
  --bin <path>      where to write the launcher; default: ${path.relative(process.cwd(), HERE) || "."}
  --profile <name>  default profile written into the launcher: fashioncraft | user | full (default fashioncraft)
  --generic         portable launcher: node and pi resolved at run time, no machine paths baked in
  --no-logins       do not copy models.json, models-store.json, auth.json from ~/.pi/agent
  --help            this text`;
}

function parseArgs(argv) {
  const out = { generic: false, logins: true, profile: "fashioncraft" };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") out.help = true;
    else if (arg === "--generic") out.generic = true;
    else if (arg === "--no-logins") out.logins = false;
    else if (arg === "--dir" || arg === "--bin" || arg === "--profile") {
      const value = argv[++i];
      if (!value) throw new Error(`${arg} needs a value`);
      out[arg.slice(2)] = value;
    } else throw new Error(`unknown option '${arg}'`);
  }
  if (!["fashioncraft", "user", "full"].includes(out.profile)) throw new Error(`unknown profile '${out.profile}'`);
  return out;
}

/** The app's per-user agent dir, used when the app does not pass FASHIONCRAFT_ACP_DIR. */
export function defaultAgentDir(platform = process.platform, env = process.env, home = os.homedir()) {
  // The folder the app's Assistant opens: FashionCraft's session folder (under
  // FASHIONCRAFT_DATA_DIR when the app is given one), then `pi-agent`.
  const session = env.FASHIONCRAFT_DATA_DIR ? path.join(env.FASHIONCRAFT_DATA_DIR, "session")
    : platform === "darwin" ? path.join(home, "Library", "Application Support", "FashionCraft", "session")
    : platform === "win32" ? path.join(env.LOCALAPPDATA || path.join(home, "AppData", "Local"), "FashionCraft", "session")
    : path.join(env.XDG_DATA_HOME || path.join(home, ".local", "share"), "fashioncraft", "session");
  return path.join(session, "pi-agent");
}

/** Find `pi` the way a desktop app's PATH would not: PATH first, then the usual install folders. */
export function findPi(env = process.env, platform = process.platform, home = os.homedir()) {
  const names = platform === "win32" ? ["pi.cmd", "pi.exe", "pi"] : ["pi"];
  const dirs = [
    ...String(env.PATH || "").split(path.delimiter).filter(Boolean),
    ...(platform === "win32"
      ? [path.join(env.APPDATA || path.join(home, "AppData", "Roaming"), "npm"), path.join(home, "AppData", "Roaming", "npm")]
      : ["/opt/homebrew/bin", "/usr/local/bin", path.join(home, ".local", "bin"), path.join(home, ".volta", "bin"), path.join(home, ".bun", "bin")]),
  ];
  // nvm's node folders: newest version last, so search them all.
  const nvmRoot = path.join(home, ".nvm", "versions", "node");
  try {
    for (const version of fs.readdirSync(nvmRoot)) dirs.push(path.join(nvmRoot, version, "bin"));
  } catch { /* no nvm */ }
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = path.join(dir, name);
      try { if (fs.statSync(candidate).isFile()) return candidate; } catch { /* keep looking */ }
    }
  }
  return null;
}

export function launcherScript({ node, pi, adapter, profile, agentDir, generic }) {
  const nodeDir = node ? path.dirname(node) : "";
  const piDir = pi ? path.dirname(pi) : "";
  const pathDirs = [nodeDir, piDir].filter(Boolean);
  const lines = [
    "#!/bin/sh",
    "# fashioncraft-acp — launcher for FashionCraft's Pi ACP agent. Written by agent-pi/bin/install.mjs.",
  ];
  if (generic) {
    lines.push(
      "# Portable launcher: node and pi are resolved at run time (a desktop app does not read your shell's PATH).",
      "export FASHIONCRAFT_ACP_PROFILE=\"${FASHIONCRAFT_ACP_PROFILE:-" + profile + "}\"",
      // The app's session folder, then pi-agent: where the Assistant's agent lives (defaultAgentDir).
      "if [ -z \"$FASHIONCRAFT_ACP_DIR\" ]; then",
      "  if [ -n \"$FASHIONCRAFT_DATA_DIR\" ]; then",
      "    FASHIONCRAFT_ACP_DIR=\"$FASHIONCRAFT_DATA_DIR/session/pi-agent\"",
      "  else",
      "    case \"$(uname -s)\" in",
      "      Darwin) FASHIONCRAFT_ACP_DIR=\"$HOME/Library/Application Support/FashionCraft/session/pi-agent\" ;;",
      "      MINGW*|MSYS*|CYGWIN*) FASHIONCRAFT_ACP_DIR=\"${LOCALAPPDATA:-$HOME/AppData/Local}/FashionCraft/session/pi-agent\" ;;",
      "      *) FASHIONCRAFT_ACP_DIR=\"${XDG_DATA_HOME:-$HOME/.local/share}/fashioncraft/session/pi-agent\" ;;",
      "    esac",
      "  fi",
      "fi",
      "export FASHIONCRAFT_ACP_DIR",
      "for d in \"$HOME/.nvm/versions/node\"/*/bin /opt/homebrew/bin /usr/local/bin \"$HOME/.local/bin\" \"$HOME/.volta/bin\" \"$HOME/.bun/bin\"; do",
      "  [ -d \"$d\" ] && PATH=\"$d:$PATH\"",
      "done",
      "NODE=\"${FASHIONCRAFT_ACP_NODE:-node}\"",
      "HERE=\"$(cd \"$(dirname \"$0\")\" && pwd)\"",
      "exec \"$NODE\" \"$HERE/../acp/fashioncraft-acp.mjs\" \"$@\"",
    );
  } else {
    lines.push(
      "# A desktop app does not read your shell's PATH: the node and pi found at install time are put back here.",
      "export PATH=\"" + pathDirs.join(":") + ":/opt/homebrew/bin:/usr/local/bin:$PATH\"",
      "export FASHIONCRAFT_ACP_PROFILE=\"${FASHIONCRAFT_ACP_PROFILE:-" + profile + "}\"",
      "export FASHIONCRAFT_ACP_DIR=\"${FASHIONCRAFT_ACP_DIR:-" + agentDir + "}\"",
      "exec \"" + (node || "node") + "\" \"" + adapter + "\" \"$@\"",
    );
  }
  return lines.join("\n") + "\n";
}

export function windowsLauncher({ node, pi, adapter, profile, agentDir }) {
  const nodeDir = node ? path.dirname(node) : "";
  const piDir = pi ? path.dirname(pi) : "";
  return [
    "@echo off",
    "rem fashioncraft-acp — launcher for FashionCraft's Pi ACP agent. Written by agent-pi/bin/install.mjs.",
    `set "PATH=${[nodeDir, piDir].filter(Boolean).join(";")};%PATH%"`,
    `if not defined FASHIONCRAFT_ACP_PROFILE set "FASHIONCRAFT_ACP_PROFILE=${profile}"`,
    `if not defined FASHIONCRAFT_ACP_DIR set "FASHIONCRAFT_ACP_DIR=${agentDir}"`,
    `"${node || "node"}" "${adapter}" %*`,
    "",
  ].join("\r\n");
}

export function install(options = {}) {
  const platform = options.platform || process.platform;
  const home = options.home || os.homedir();
  const env = options.env || process.env;
  const agentDir = path.resolve(options.dir || defaultAgentDir(platform, env, home));
  const binDir = path.resolve(options.bin || HERE);
  const profile = options.profile || "fashioncraft";
  const node = options.node || process.execPath;
  const pi = options.pi !== undefined ? options.pi : findPi(env, platform, home);
  const copied = [];
  fs.mkdirSync(agentDir, { recursive: true, mode: 0o700 });
  if (options.logins !== false) {
    for (const name of ["models.json", "models-store.json", "auth.json"]) {
      const src = path.join(home, ".pi", "agent", name);
      const dst = path.join(agentDir, name);
      try {
        if (!fs.statSync(src).isFile()) continue;
        fs.copyFileSync(src, dst);
        fs.chmodSync(dst, 0o600);
        copied.push(name);
      } catch { /* not present */ }
    }
    // The person's default model goes along, and nothing else of their settings (never their
    // packages or extensions): without it Pi answers with the first provider it holds a login
    // for, which may not be the one they use.
    try {
      const theirs = JSON.parse(fs.readFileSync(path.join(home, ".pi", "agent", "settings.json"), "utf8"));
      if (typeof theirs.defaultProvider === "string" && theirs.defaultProvider && typeof theirs.defaultModel === "string" && theirs.defaultModel) {
        const dst = path.join(agentDir, "settings.json");
        fs.writeFileSync(dst, JSON.stringify({ defaultProvider: theirs.defaultProvider, defaultModel: theirs.defaultModel }, null, 1) + "\n", { mode: 0o600 });
        fs.chmodSync(dst, 0o600);
        copied.push("settings.json (default model)");
      }
    } catch { /* no settings, or no default to take */ }
  }
  fs.mkdirSync(binDir, { recursive: true });
  const scriptPath = path.join(binDir, "fashioncraft-acp");
  const script = launcherScript({ node, pi, adapter: ADAPTER, profile, agentDir, generic: !!options.generic });
  fs.writeFileSync(scriptPath, script, { mode: 0o755 });
  fs.chmodSync(scriptPath, 0o755);
  const written = [scriptPath];
  if (platform === "win32" && !options.generic) {
    const cmdPath = path.join(binDir, "fashioncraft-acp.cmd");
    fs.writeFileSync(cmdPath, windowsLauncher({ node, pi, adapter: ADAPTER, profile, agentDir }));
    written.push(cmdPath);
  }
  return { agentDir, binDir, scriptPath, written, copied, node, pi, profile };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const args = parseArgs(process.argv.slice(2));
    if (args.help) { console.log(usage()); process.exit(0); }
    const result = install(args);
    console.log(`agent dir: ${result.agentDir}${result.copied.length ? ` (copied: ${result.copied.join(", ")})` : ""}`);
    console.log(`launcher: ${result.written.join(", ")}`);
    console.log(`node: ${result.node}`);
    console.log(`pi: ${result.pi || "not found (the launcher falls back to PATH)"}`);
  } catch (e) {
    console.error(`install: ${e.message}`);
    console.error(usage());
    process.exit(2);
  }
}
