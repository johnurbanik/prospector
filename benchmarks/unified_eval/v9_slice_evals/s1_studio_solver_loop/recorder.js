// Stands in for the `claude` npm entrypoint that Prospector looks up on PATH. It passes the same
// arguments, stdin and stdout through to the real CLI and keeps a copy of each exchange.
// Prospector clears the environment, so the log directory and CLI path come from files next to TEMP.
const fs = require("fs"), path = require("path"), { spawnSync } = require("child_process");
const dir = path.join(process.env.TEMP, "..", "log");
const config = JSON.parse(fs.readFileSync(path.join(dir, "config.json"), "utf8"));
const input = fs.readFileSync(0);
const n = String(fs.readdirSync(dir).filter((f) => f.endsWith(".prompt.txt")).length + 1).padStart(2, "0");
const save = (kind, data) => fs.writeFileSync(path.join(dir, `${n}.${kind}`), data);
save("prompt.txt", input);
if (config.replies) {
  process.stdout.write(config.replies[Math.min(Number(n), config.replies.length) - 1]);
  process.exit(0);
}
const t0 = Date.now();
const r = spawnSync(config.claude, process.argv.slice(2), { input, maxBuffer: 1 << 26, windowsHide: true });
save("reply.txt", r.stdout || "");
save("meta.json", JSON.stringify({ seconds: (Date.now() - t0) / 1000, status: r.status, stderr: String(r.stderr || "").slice(-400) }));
process.stdout.write(r.stdout || "", () => process.exit(r.status === null ? 1 : r.status));
