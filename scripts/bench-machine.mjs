// 内嵌 Tectonic 基准的进程地板与机器/CLI/捆绑包信息收集（自 bench-embedded.mjs 逐字外移）。
//
// 职责：measureFloor（进程地板计时）、sampleMachineLoad（负载采样）与 machineInfo/cliInfo/bundleInfo（系统/CLI/捆绑包信息）。
// 供 bench-embedded.mjs 的主流程与报告骨架共享；本模块无主流程副作用。

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { BUNDLE, BUNDLE_ABS, CLI, LOGS, ROOT, SAMPLES } from "./bench-embedded-config.mjs";
import { stats } from "./bench-util.mjs";
import { rel, runCli } from "./bench-tools.mjs";

function measureFloor(tierDir) {
  const floorLogs = join(LOGS, "_floor");
  mkdirSync(floorLogs, { recursive: true });
  const run = (label, args) => {
    const recs = [];
    for (let i = 1; i <= SAMPLES; i++) {
      const r = runCli(args, { logPrefix: join(floorLogs, `${label}-${i}`) });
      recs.push({ index: i, wall_ms: r.wall_ms, exit_code: r.exit_code, ok: r.json ? r.json.ok : null });
    }
    return { samples: recs, wall_ms: stats(recs.map((x) => x.wall_ms)) };
  };
  return {
    note: "进程地板：spawn→退出→JSON 可见的墙钟。help 是纯进程；settings/open 含建 Session + 打开项目 + 读设置。",
    help: run("help", ["help"]),
    settings: run("settings", ["--project", tierDir, "settings"]),
    open: run("open", ["--project", tierDir, "open"]),
  };
}

/** 机器负载采样（每档前后各一次；用 pwsh 一次性取 CPU 负载/空闲内存/进程数）。 */
function sampleMachineLoad() {
  const ps = spawnSync(
    "pwsh",
    [
      "-NoProfile",
      "-Command",
      "$c=Get-CimInstance Win32_Processor; $o=Get-CimInstance Win32_OperatingSystem; " +
        "[pscustomobject]@{cpu_load_pct=(($c | Measure-Object -Property LoadPercentage -Average).Average); " +
        "free_mb=[math]::Round($o.FreePhysicalMemory/1KB,0); proc_count=(Get-Process).Count} | ConvertTo-Json -Compress",
    ],
    { stdio: ["ignore", "pipe", "ignore"], encoding: "utf8", timeout: 30_000 }
  );
  try {
    const o = JSON.parse(ps.stdout);
    return { sampled_at: new Date().toISOString(), ...o };
  } catch {
    return null;
  }
}

function machineInfo() {
  const ps = spawnSync(
    "pwsh",
    [
      "-NoProfile",
      "-Command",
      "$c=Get-CimInstance Win32_Processor; $o=Get-CimInstance Win32_OperatingSystem; " +
        "[pscustomobject]@{cpu=$c.Name; cores=$c.NumberOfCores; logical=$c.NumberOfLogicalProcessors; " +
        "ram_gb=[math]::Round($o.TotalVisibleMemorySize/1MB,2); os=$o.Caption; build=$o.BuildNumber} | ConvertTo-Json -Compress",
    ],
    { stdio: ["ignore", "pipe", "ignore"], encoding: "utf8", timeout: 30_000 }
  );
  try {
    return JSON.parse(ps.stdout);
  } catch {
    return null;
  }
}

function cliInfo() {
  const st = statSync(CLI);
  const hash = createHash("sha256").update(readFileSync(CLI)).digest("hex");
  const git = spawnSync("git", ["rev-parse", "HEAD"], { cwd: ROOT, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  const dirty = spawnSync("git", ["status", "--porcelain", "--", "crates", "src-tauri", "src", "scripts", "docs"], {
    cwd: ROOT,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  });
  return {
    path: rel(CLI),
    bytes: st.size,
    mtime: st.mtime.toISOString(),
    sha256: hash,
    git_head: (git.stdout || "").trim(),
    product_code_dirty: (dirty.stdout || "").trim() ? (dirty.stdout || "").trim().split(/\r?\n/) : [],
  };
}

function bundleInfo() {
  const files = [];
  const walk = (d) => {
    for (const name of readdirSync(d)) {
      const p = join(d, name);
      const st = statSync(p);
      if (st.isDirectory()) walk(p);
      else files.push({ path: rel(p), bytes: st.size });
    }
  };
  if (!existsSync(BUNDLE_ABS)) return { path: BUNDLE, exists: false };
  walk(BUNDLE_ABS);
  const sha = files.find((f) => f.path.endsWith("/SHA256SUM") || f.path === "SHA256SUM");
  let digest = null;
  if (sha) {
    const body = readFileSync(join(ROOT, sha.path), "utf8").trim();
    digest = /^[0-9a-f]{64}$/i.test(body) ? body.toLowerCase() : null;
  }
  return {
    path: BUNDLE,
    exists: true,
    files: files.length,
    bytes: files.reduce((a, f) => a + f.bytes, 0),
    digest,
    has_sha256sum: Boolean(sha),
  };
}

export { measureFloor, sampleMachineLoad, machineInfo, cliInfo, bundleInfo };
