import { readdir, readFile } from "node:fs/promises";
import { describe, expect, it } from "vitest";

const workflows = new URL("../.github/workflows/", import.meta.url);
const COMMAND = /^\s*(?:\$\w+ = \(?)?(?:cargo|gh|node|npm|npx|rustc)\s/gm;

/**
 * Names the steps that can hide a failed command.
 *
 * GitHub takes only the last exit code of a PowerShell step, so a command that fails earlier is ignored unless
 * PowerShell is told to stop. A step is a risk when it has several lines, runs in PowerShell and starts one of the
 * commands above.
 */
function unguardedSteps(workflow) {
  return workflow.split(/\n(?= {2}[\w-]+:\n)/).flatMap((job) => {
    const windowsOnly = /\n {4}runs-on: windows/.test(job);
    return job
      .split(/\n {6}- /)
      .slice(1)
      .filter((step) => {
        const shell = step.match(/\n {8}shell: (\w+)/)?.[1] ?? (windowsOnly ? "pwsh" : "bash");
        const script = step.split(/\n {8}run: \|\n/)[1];
        return (
          shell === "pwsh" &&
          script?.match(COMMAND) &&
          !script.trimStart().startsWith("$PSNativeCommandUseErrorActionPreference = $true\n")
        );
      })
      .map((step) => step.split("\n")[0].replace("name: ", ""));
  });
}

describe("Windows workflow steps", () => {
  it("finds a PowerShell step that ignores a failing command", () => {
    const job = (runner, shell, script) =>
      `jobs:\n  job:\n    runs-on: ${runner}\n    steps:\n      - name: Prove\n${shell}        run: |\n${script}`;
    const commands = "          node a.mjs\n          node b.mjs\n";
    const guard = "          $PSNativeCommandUseErrorActionPreference = $true\n";

    expect(unguardedSteps(job("windows-2025", "", commands))).toEqual(["Prove"]);
    expect(unguardedSteps(job("${{ matrix.os }}", "        shell: pwsh\n", commands))).toEqual(["Prove"]);
    expect(unguardedSteps(job("windows-2025", "", guard + commands))).toEqual([]);
    expect(unguardedSteps(job("windows-2025", "        shell: bash\n", commands))).toEqual([]);
    expect(unguardedSteps(job("ubuntu-24.04", "", commands))).toEqual([]);
  });

  it("stops every PowerShell step at the first failing command", async () => {
    const files = (await readdir(workflows)).filter((name) => name.endsWith(".yml"));
    const found = await Promise.all(
      files.map(async (name) =>
        unguardedSteps(await readFile(new URL(name, workflows), "utf8")).map((step) => `${name}: ${step}`),
      ),
    );
    expect(found.flat()).toEqual([]);
  });
});
