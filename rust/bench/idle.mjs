// Idle and network-audit sampler for one gateway process (architect's verification tool).
// Samples RSS and CPU of the app process every second, the physical footprint every
// 30 seconds (when vmmap is available), its child processes, and — three times, five
// seconds apart — the ESTABLISHED outbound sockets it holds. Prints one JSON object.
import fs from "node:fs";
import { execSync } from "node:child_process";

const args = process.argv.slice(2);
const arg = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 && args[i + 1] !== undefined ? args[i + 1] : fallback;
};

const pidFile = arg("--pid-file", "");
const seconds = Number(arg("--seconds", "120"));
const label = arg("--label", "idle");
const pid = Number(fs.readFileSync(pidFile, "utf8").trim());

function sh(cmd) {
  try {
    return execSync(cmd, { stdio: ["ignore", "pipe", "ignore"] }).toString();
  } catch {
    return "";
  }
}

function sampleRss() {
  const out = sh(`ps -o rss=,pcpu= -p ${pid}`).trim().split(/\s+/);
  return { rssKB: Number(out[0]), cpuPercent: Number(out[1]) };
}

function footprintMB() {
  const out = sh(`vmmap -summary ${pid} 2>/dev/null`);
  const m = out.match(/Physical footprint:\s+([\d.]+)M/);
  return m ? Number(m[1]) : null;
}

function children() {
  const kids = sh(`pgrep -P ${pid}`).trim().split(/\s+/).filter(Boolean);
  return kids.map((kid) => {
    const rss = Number(sh(`ps -o rss= -p ${kid}`).trim());
    const command = sh(`ps -o command= -p ${kid}`).trim().slice(0, 160);
    return { pid: Number(kid), rssKB: rss, command };
  });
}

function outbound() {
  const out = sh(`lsof -nP -i -a -p ${pid}`);
  const established = [];
  const listening = [];
  for (const line of out.split("\n")) {
    if (/\(ESTABLISHED\)/.test(line)) {
      const m = line.match(/(\S+)->(\S+)/);
      if (m) established.push(`${m[1]}->${m[2]}`);
    } else if (/\(LISTEN\)/.test(line)) {
      const m = line.match(/TCP (\S+)/);
      if (m) listening.push(m[1]);
    }
  }
  return { established, listening };
}

const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return s.length ? s[Math.floor(s.length / 2)] : null;
};

const samples = [];
const footprints = [];
const audits = [];
const auditAt = new Set([10, 15, 20]);
const started = Date.now();
for (let t = 0; t <= seconds; t += 1) {
  const wait = started + t * 1000 - Date.now();
  if (wait > 0) await new Promise((r) => setTimeout(r, wait));
  samples.push({ t, ...sampleRss() });
  if (t % 30 === 0) footprints.push({ t, footprintMB: footprintMB() });
  if (auditAt.has(t)) audits.push({ t, ...outbound() });
}

const rss = samples.map((s) => s.rssKB / 1024);
const cpu = samples.map((s) => s.cpuPercent);
const at = (sec) => {
  const s = samples.find((x) => x.t === sec);
  return s ? Number((s.rssKB / 1024).toFixed(1)) : null;
};
const result = {
  mode: "idle",
  label,
  pid,
  durationSeconds: seconds,
  rssAt5sMB: at(5),
  rssAt30sMB: at(30),
  rssAt120sMB: at(120),
  rssMedianMB: Number(median(rss).toFixed(1)),
  rssPeakMB: Number(Math.max(...rss).toFixed(1)),
  cpuMedianPercent: median(cpu),
  cpuPeakPercent: Math.max(...cpu),
  physicalFootprintMB: footprints.filter((f) => f.footprintMB !== null),
  children: children(),
  outboundAudits: audits,
};
process.stdout.write(JSON.stringify(result, null, 1) + "\n");
