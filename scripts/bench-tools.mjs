// 内嵌 Tectonic 基准的 CLI 运行工具（自 bench-embedded.mjs 逐字外移）。
//
// 职责：rel（把绝对路径转成相对仓库根的显示路径）与 runCli（spawn 一次 release CLI，
// 重定向 stdout/stderr 到文件并解析其 JSON 与分阶段日志）。供 bench-embedded.mjs 与各外移段共享。

import { spawnSync } from "node:child_process";
import { closeSync, openSync, readFileSync } from "node:fs";
import { CLI, ENV, ROOT } from "./bench-embedded-config.mjs";
import { hrtimeMs, r1, parseFormatPath, parsePasses, parsePhase } from "./bench-util.mjs";

const rel = (p) => p.replace(ROOT + "\\", "").replaceAll("\\", "/");

/**
 * 跑一次 CLI。返回墙钟 + 解析后的 JSON + stderr 里的分阶段/趟数日志。
 * stdout/stderr 用 fd 重定向到文件（沙箱下管道 stdio 会 EPERM）。
 */
function runCli(args, { logPrefix, timeoutMs = 600_000 } = {}) {
  const outPath = `${logPrefix}.json`;
  const errPath = `${logPrefix}.err`;
  const outFd = openSync(outPath, "w");
  const errFd = openSync(errPath, "w");
  const t0 = hrtimeMs();
  const r = spawnSync(CLI, args, {
    cwd: ROOT,
    env: ENV,
    stdio: ["ignore", outFd, errFd],
    timeout: timeoutMs,
    windowsHide: true,
  });
  const wallMs = hrtimeMs() - t0;
  closeSync(outFd);
  closeSync(errFd);

  const stdout = readFileSync(outPath, "utf8");
  const stderr = readFileSync(errPath, "utf8");
  let json = null;
  try {
    json = JSON.parse(stdout);
  } catch {
    json = null;
  }
  const compile = json && json.compile ? json.compile : null;
  const phase = parsePhase(stderr);
  return {
    wall_ms: r1(wallMs),
    exit_code: r.status ?? -1,
    timed_out: r.error?.code === "ETIMEDOUT",
    json,
    compile,
    phase,
    passes_log: parsePasses(stderr),
    format_generated: /format 已生成并落产品缓存/.test(stderr),
    format_path: parseFormatPath(stderr),
    log_json: rel(outPath),
    log_err: rel(errPath),
    stderr_bytes: Buffer.byteLength(stderr),
  };
}

export { rel, runCli };
