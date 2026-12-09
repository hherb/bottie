import { describe, expect, it } from "vitest";
import { GenerationRunState } from "./generation-run.svelte";

/** The flag that makes Stop do nothing once a run is over (#296). */
describe("GenerationRunState.finalizing", () => {
  it("is set for the newest run only", () => {
    const state = new GenerationRunState();
    const replaced = state.begin("chat");
    const newest = state.begin("chat");

    state.markFinalizing(replaced);
    expect(state.finalizing).toBe(false);
    state.markFinalizing(newest);
    expect(state.finalizing).toBe(true);
  });

  const clears: [string, (state: GenerationRunState, run: number) => void][] = [
    ["finish", (state, run) => state.finish(run)],
    ["retire", (state) => state.retire()],
    ["begin", (state) => state.begin("image")],
  ];
  for (const [name, clear] of clears) {
    it(`is cleared by ${name}`, () => {
      const state = new GenerationRunState();
      const run = state.begin("chat");
      state.markFinalizing(run);

      clear(state, run);

      expect(state.finalizing).toBe(false);
    });
  }
});
