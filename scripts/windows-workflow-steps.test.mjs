import { readdir, readFile } from "node:fs/promises";
import { describe, expect, it } from "vitest";

const workflows = new URL("../.github/workflows/", import.meta.url);
const GUARD = "$PSNativeCommandUseErrorActionPreference = $true\n";
// shortcut: other programs (`git`, `tar`, `python`) and a command after `if (…) {` are not seen, add them when a step
// uses one.
const COMMAND = /^\s*(?:\$\w+ = \(?)?(?:&|cargo|gh|node|npm|npx|rustc)\s/m;

/**
 * Names the steps that can hide a failed program.
 *
 * GitHub fails a PowerShell step on a PowerShell error or on the exit code of the last program the step ran, so a
 * program that fails earlier is ignored unless `$PSNativeCommandUseErrorActionPreference` is set. A step is reported
 * when its `run:` block starts one of the commands above, its shell is not Bash, and it is not a `pwsh` step that sets
 * the preference on its first line.
 *
 * shortcut: `defaults.run.shell` and composite actions are not read, add them when a workflow uses one.
 */
function unguardedSteps(workflow) {
  return workflow.split(/\n(?= {2}[\w-]+:\n)/).flatMap((job) => {
    // A matrix job counts as Windows: there a step without `shell:` runs in PowerShell on the Windows runner.
    const defaultShell = /\n {4}runs-on: (?:ubuntu|macos)/.test(job) ? "bash" : "pwsh";
    return job
      .split(/\n {6}- /)
      .slice(1)
      .filter((step) => {
        const shell = step.match(/\n {8}shell: (\w+)/)?.[1] ?? defaultShell;
        const script = step.split(/\n {8}run: \|[-+]?\n/)[1];
        const guarded = shell === "pwsh" && script?.trimStart().startsWith(GUARD);
        return shell !== "bash" && script && COMMAND.test(script) && !guarded;
      })
      .map((step) => step.split("\n")[0].replace("name: ", ""));
  });
}

/** Reads every workflow with Unix line endings, which a Windows checkout does not have. */
async function workflowTexts() {
  const names = (await readdir(workflows)).filter((name) => name.endsWith(".yml"));
  return Promise.all(
    names.map(async (name) => [name, (await readFile(new URL(name, workflows), "utf8")).replaceAll("\r\n", "\n")]),
  );
}

describe("Windows workflow steps", () => {
  it("finds a PowerShell step that ignores a failing command", () => {
    const job = (runner, shell, script) =>
      `jobs:\n  job:\n    runs-on: ${runner}\n    steps:\n      - name: Prove\n${shell}        run: |\n${script}`;
    const commands = "          node a.mjs\n          node b.mjs\n";
    const tools = "          & $tool reset\n          & $tool test\n";
    const guard = `          ${GUARD}`;
    const pwsh = "        shell: pwsh\n";

    expect(unguardedSteps(job("windows-2025", "", commands))).toEqual(["Prove"]);
    expect(unguardedSteps(job("windows-2025", "", tools))).toEqual(["Prove"]);
    expect(
      unguardedSteps(job("windows-2025", "", "          node a.mjs\n" + guard + "          node b.mjs\n")),
    ).toEqual(["Prove"]);
    expect(unguardedSteps(job("${{ matrix.os }}", pwsh, commands))).toEqual(["Prove"]);
    expect(unguardedSteps(job("${{ matrix.os }}", "", commands))).toEqual(["Prove"]);
    expect(unguardedSteps(job("windows-2025", pwsh, commands).replace("run: |\n", "run: |-\n"))).toEqual(["Prove"]);
    // Windows PowerShell 5.1 does not know the preference, so the guard cannot help there.
    expect(unguardedSteps(job("windows-2025", "        shell: powershell\n", guard + commands))).toEqual(["Prove"]);

    expect(unguardedSteps(job("windows-2025", "", guard + commands))).toEqual([]);
    expect(unguardedSteps(job("${{ matrix.os }}", pwsh, guard + commands))).toEqual([]);
    expect(unguardedSteps(job("windows-2025", "        shell: bash\n", commands))).toEqual([]);
    expect(unguardedSteps(job("ubuntu-24.04", "", commands))).toEqual([]);
  });

  it("stops every PowerShell step at the first failing command", async () => {
    const found = (await workflowTexts()).flatMap(([name, text]) =>
      unguardedSteps(text).map((step) => `${name}: ${step}`),
    );
    expect(found).toEqual([]);
  });

  // Without this the test above also passes when the detector reads no step at all.
  it("reports every guarded step once its guard is removed", async () => {
    const texts = (await workflowTexts()).map(([, text]) => text);
    const guards = texts.join("").split(GUARD).length - 1;
    const reported = texts.flatMap((text) => unguardedSteps(text.replaceAll(GUARD, "\n")));
    expect(guards).toBeGreaterThan(0);
    expect(reported).toHaveLength(guards);
  });
});
