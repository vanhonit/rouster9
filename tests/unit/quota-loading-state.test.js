import { describe, expect, it } from "vitest";

import { buildRefreshLoadingState } from "../../src/app/(dashboard)/dashboard/usage/components/ProviderLimits/utils.js";

const claude = { id: "claude-1", provider: "claude" };
const codex = { id: "codex-1", provider: "codex" };

describe("buildRefreshLoadingState", () => {
  it("does not mark an account that this refresh skips", () => {
    const previous = { "claude-1": false, "codex-1": false };
    expect(buildRefreshLoadingState(previous, [claude, codex], [codex])).toEqual({
      "claude-1": false,
      "codex-1": true,
    });
  });

  it("keeps a skipped account loading while its own request is still running", () => {
    const previous = { "claude-1": true, "codex-1": false };
    expect(buildRefreshLoadingState(previous, [claude, codex], [codex])).toEqual({
      "claude-1": true,
      "codex-1": true,
    });
  });

  it("marks every fetched account and drops the ones no longer shown", () => {
    const previous = { "gone-1": true, "claude-1": false };
    expect(buildRefreshLoadingState(previous, [claude, codex], [claude, codex])).toEqual({
      "claude-1": true,
      "codex-1": true,
    });
  });
});
