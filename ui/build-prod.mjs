import cp from "node:child_process";
import { createRequire } from "node:module";
import { resolve } from "node:path";

// Some Windows sandboxes deny libuv's named pipes, even for node -v.
// Keep the original CLI and plugins. Only change the service transport.
const cli = "./node_modules/bevy-react/bin/cli.mjs";
const connected = process.argv[2] === "--connected";
if (connected) {
  process.argv.splice(2, 1);
  const spawn = cp.spawn;
  const input = process.stdin;
  const output = process.stdout;
  // stdout carries binary protocol frames exclusively.
  Object.defineProperty(process, "stdout", { value: process.stderr });
  globalThis.console = new console.Console(process.stderr);
  cp.spawn = function (file, args, options) {
    if (resolve(file) !== process.env.DOPPELY_ESBUILD ||
        args.join(" ") !== process.env.DOPPELY_SERVICE) {
      return spawn(file, args, options);
    }
    cp.spawn = spawn;
    return Object.assign(input, {
      stdin: output, stdout: input, kill: () => output.end(),
    });
  };
}

let fallback = false;
if (!connected && process.platform === "win32" && process.arch === "x64") {
  const probe = cp.spawnSync(process.execPath, ["-v"], { stdio: ["pipe", "pipe", "inherit"] });
  fallback = probe.error?.code === "EPERM";
}
if (fallback) {
  console.error("[build] Windows pipe EPERM, using inherited esbuild streams");
  const require = createRequire(import.meta.url);
  const exe = process.env.ESBUILD_BINARY_PATH || require.resolve("@esbuild/win32-x64/esbuild.exe");
  const result = cp.spawnSync("py", ["-3", "-I", "-B", "build-pipes.py",
    process.execPath, resolve(exe), require("esbuild").version], { stdio: "inherit" });
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
} else {
  await import(cli);
}
