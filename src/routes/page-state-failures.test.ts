import { expect, it, vi } from "vitest";

import { nextMessageId, type Message } from "#lib/presentation.ts";
import { PageState } from "./page-state.svelte";

/** Ends a chat run whose live reply is `live`, and returns what the page shows after the history reload. */
async function shownAfterReload(live: Partial<Message>, stored: Partial<Message> | null): Promise<Message[]> {
  const request: Message = { id: nextMessageId(), storageId: "request", role: "user", content: "Hello" };
  const reply: Message = { id: nextMessageId(), role: "assistant", content: "", ...live };
  const reloaded: Message[] = [{ ...request, id: nextMessageId() }];
  if (stored) reloaded.push({ id: nextMessageId(), storageId: "reply", role: "assistant", content: "", ...stored });
  const state = new PageState();
  vi.spyOn(state.history, "refreshAfterGeneration").mockResolvedValue(reloaded);
  const run = state.run.begin("chat");
  state.messages = [request, reply];
  state.run.activeAssistantId = reply.id;

  await state.finalizeNativeGeneration(run);

  expect(state.isGenerating).toBe(false);
  const shown = state.messages;
  state.dispose();
  return shown;
}

const REASON = "The server sent two tool calls with the same id.";
const STORED = { error: true, meta: "Generation failed · saved partial response", retryable: true };

it("keeps the reason of a failed reply when the history reload replaces it (#361)", async () => {
  const nothingSaved = { ...STORED, content: "Generation failed before any response was saved." };
  const partial = `Half a sen\n\nGeneration stopped: ${REASON}`;

  for (const [live, stored] of [
    [REASON, nothingSaved],
    [partial, { ...STORED, content: "Half a sen" }],
  ] as const) {
    const shown = await shownAfterReload({ content: live, error: true }, stored);
    // The rest is the stored reply: its identity is needed to rate, branch or retry it.
    expect(shown.at(-1)).toMatchObject({ ...STORED, content: live, storageId: "reply" });
    expect(shown).toHaveLength(2);
  }
});

it("keeps a reply that was refused before the store knew of it (#361)", async () => {
  const shown = await shownAfterReload({ content: "Stop local voice capture first.", error: true }, null);
  expect(shown.map((message) => message.content)).toEqual(["Hello", "Stop local voice capture first."]);
  expect(shown.at(-1)?.error).toBe(true);
});

it("shows the stored reply when the run did not fail", async () => {
  const shown = await shownAfterReload({ content: "Generation stopped." }, { content: "Stored text" });
  expect(shown.at(-1)?.content).toBe("Stored text");
  expect(await shownAfterReload({ content: "" }, null)).toHaveLength(1);
});
