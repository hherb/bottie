import { render } from "svelte/server";
import { describe, expect, it } from "vitest";

import StorageStartup from "./StorageStartup.svelte";

describe("StorageStartup", () => {
  it("shows the check in progress", () => {
    const body = render(StorageStartup, { props: { error: null } }).body;

    expect(body).toContain("Checking local data…");
    expect(body).not.toContain("<button");
  });

  it("blocks startup with the reason and a way to check again when the check failed (#284)", () => {
    const body = render(StorageStartup, { props: { error: "bridge down" } }).body;

    expect(body).toContain('role="alert"');
    expect(body).toContain("Bottie could not check its local data: bridge down.");
    expect(body).toContain("Chat stays closed until the check works.");
    expect(body).toMatch(/<button type="button"[^>]*>Check again<\/button>/);
  });
});
