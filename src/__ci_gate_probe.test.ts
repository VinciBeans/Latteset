import { describe, it, expect } from "vitest";

/**
 * CI 门禁拦截探针（一次性验证用，验证完即删）。
 *
 * 目的：验证 ruleset 的 required_status_checks「CI gate」在 ci-gate 变红时
 * 确实拦截合并。本文件**类型干净**（`npm run build` 的 vue-tsc 能过），
 * 但断言故意失败 ⇒ `npm run test`（vitest）必红 ⇒ check 作业失败 ⇒
 * ci-gate 聚合为 failure ⇒ 合并应被门禁拦下。
 */
describe("ci-gate block probe（故意失败）", () => {
  it("断言 1 === 2 必败，用于触发 ci-gate 红", () => {
    expect(1).toBe(2);
  });
});