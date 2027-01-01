import { beforeEach, expect, it, vi } from "vitest";

import type { StreamEvent } from "#lib/inference.ts";
import type { Message } from "#lib/presentation.ts";

const inference = vi.hoisted(() => ({ startChat: vi.fn() }));
vi.mock("#lib/inference.ts", async (original) => ({ ...(await original<object>()), ...inference }));

import { startChatGeneration, type ChatRunHost } from "./chat-run";

/** Builds only what a chat run reads and changes on the page. */
function host(): ChatRunHost {
  return {
    run: { begin: () => 1, isCurrent: () => true, cancellationRequested: false },
    messages: [] as Message[],
    provider: { selectedModel: { providerId: "ollama", modelId: "m", displayName: "M", providerName: "Ollama" } },
    memory: {},
    web: {},
    email: {},
    microphone: { refreshAfterSubmission: async () => {} },
    interaction: { scrollToBottom: async () => {} },
    finalizeNativeGeneration: async () => {},
  } as unknown as ChatRunHost;
}

/** Streams the given events into one reply and returns the line shown under it. */
async function metaAfter(events: StreamEvent[]): Promise<string | undefined> {
  const page = host();
  inference.startChat.mockImplementation(async (_request, _context, onEvent: (event: StreamEvent) => void) => {
    events.forEach(onEvent);
    return { runId: "run" };
  });
  await startChatGeneration(page, { conversationId: "c", requestMessageId: "r" });
  return page.messages.at(-1)?.meta;
}

beforeEach(() => {
  inference.startChat.mockReset();
});

const LIMIT: StreamEvent = { type: "output_limit_reached", runId: "run" };

it("says under a completed reply that it stopped at the output limit (#351)", async () => {
  const completed: StreamEvent = { type: "completed", runId: "run", usage: null };
  expect(await metaAfter([LIMIT, completed])).toMatch(/^Stopped at the output limit · /);
  expect(await metaAfter([completed])).not.toContain("output limit");
});

it("keeps the user's own Stop when it ends the reply after the limit", async () => {
  expect(await metaAfter([LIMIT, { type: "cancelled", runId: "run" }])).toBe("Stopped · partial response");
});
