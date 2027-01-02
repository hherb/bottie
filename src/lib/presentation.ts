import type { ProviderId, ProviderSettings, WebSearchProviderId } from "./inference";
import type { KastellanLive } from "./kastellan";
import type {
  AttachmentExtraction,
  AttachmentIndexing,
  ImageNormalization,
  ResponseRating,
  StoredGeneratedAsset,
  StoredToolInvocation,
} from "./storage";

let messageSequence = Date.now();

/** Returns the disclosure name for one fixed native search route. */
export function webSearchProviderName(providerId: WebSearchProviderId): string {
  return providerId === "exa" ? "Exa Search" : "Brave Search";
}

/** Returns a compact local time for one presentation timestamp. */
export function diagnosticTime(timestampMs: number): string {
  return new Date(timestampMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** Returns a process-unique numeric key for ephemeral message presentation. */
export function nextMessageId(): number {
  return ++messageSequence;
}

/** One message rendered in the prototype conversation. */
export type Message = {
  id: number;
  storageId?: string;
  role: "user" | "assistant";
  content: string;
  reasoning?: string;
  featured?: boolean;
  model?: string;
  meta?: string;
  /** The running reply was cut at the output-token limit; its closing meta line says so. */
  outputLimitReached?: boolean;
  error?: boolean;
  retryable?: boolean;
  rating?: ResponseRating;
  toolInvocations?: StoredToolInvocation[];
  attachments?: Attachment[];
  generatedAssets?: GeneratedAsset[];
  /** Set while a Kastellan task runs: its run id (for Stop and Correct) and progress lines. */
  kastellan?: KastellanLive;
};

/** Browser presentation for one path-free assistant-generated image. */
export type GeneratedAsset = StoredGeneratedAsset & {
  /** ID-only native protocol URL available only for completed images. */
  previewUrl: string | null;
};

/** Browser-side attachment metadata used by the presentation-only attachment preview. */
export type Attachment = {
  id: string;
  name: string;
  size: string;
  kind: "image" | "file";
  mimeType: string;
  /** ID-only native protocol URL for a bounded ready image thumbnail. */
  previewUrl: string | null;
  extraction: AttachmentExtraction;
  indexing: AttachmentIndexing;
  normalization: ImageNormalization;
};

/** One visible selected-lineage attachment linked to its durable user message. */
export type MessageAttachment = {
  messageId: string;
  attachment: Attachment;
};

/** Native application identity displayed in the sidebar, and what the native start found. */
export type RuntimeInfo = {
  name: string;
  version: string;
  storage: string;
  /** Whether the settings were lost with an unusable file; the first-run screen says so. */
  settingsReset: boolean;
};

/** Provider connection state displayed throughout the shell. */
export type ProviderStatus = "checking" | "available" | "offline" | "browser";

/** One normalized stage in the live inference activity presentation. */
export type InferenceStage = {
  icon: "shield" | "sparkles";
  label: string;
  detail: string;
};

/** Provider choices displayed in the provider selector. */
export const PROVIDER_OPTIONS: Array<{ id: ProviderId; name: string; route: "local" | "cloud" }> = [
  { id: "ollama", name: "Ollama", route: "local" },
  { id: "omlx", name: "oMLX", route: "local" },
  { id: "openai", name: "OpenAI compatible", route: "cloud" },
  { id: "anthropic", name: "Anthropic compatible", route: "cloud" },
];

/** Maximum number of attachment chips shown above the composer. */
export const MAX_COMPOSER_ATTACHMENTS = 3;

/** Maximum automatic composer height before internal scrolling begins. */
export const MAX_COMPOSER_HEIGHT_PX = 160;

/** Browser-preview defaults mirrored from the native provider configuration. */
export const DEFAULT_PROVIDER_SETTINGS: ProviderSettings = {
  omlxBaseUrl: "http://127.0.0.1:8000/",
  ollamaBaseUrl: "http://127.0.0.1:11434/",
  openaiBaseUrl: "https://api.openai.com/v1/",
  anthropicBaseUrl: "https://api.anthropic.com/v1/",
  qwenImageBaseUrl: "https://dashscope-intl.aliyuncs.com/api/v1/",
  webSearchProviderId: "brave",
  generationLimits: { maxToolRounds: 12, maxToolCalls: 24, maxOutputTokens: 8_192 },
  webNetworkPolicy: {
    httpsOnly: true,
    allowedDomains: [],
    blockedDomains: [],
  },
  setupCompleted: false,
  lastProviderId: null,
  lastModelId: null,
  memoryEnabled: false,
  webEnabled: false,
  emailEnabled: false,
};

/** Navigation fixtures retained until durable conversations are implemented. */
export const CONVERSATION_GROUPS = [
  {
    label: "Today",
    items: [
      { title: "Bottie architecture", active: true },
      { title: "Local model benchmarks", active: false },
    ],
  },
  {
    label: "Yesterday",
    items: [
      { title: "Weekend reading list", active: false },
      { title: "SQLite search notes", active: false },
    ],
  },
  {
    label: "Previous 7 days",
    items: [
      { title: "Rust async patterns", active: false },
      { title: "Kyoto in autumn", active: false },
      { title: "Camera comparison", active: false },
    ],
  },
];

/** Opening message fixtures retained until durable conversations are implemented. */
export const INITIAL_MESSAGES: Message[] = [
  {
    id: 1,
    role: "user",
    content: "Can you turn our bottie notes into a focused implementation plan?",
  },
  {
    id: 2,
    role: "assistant",
    featured: true,
    model: "Product shell fixture",
    content:
      "## A focused sequence\n\n1. Build the conversation experience.\n2. Connect inference and persistence.\n" +
      "3. Add tools behind the native boundary.\n\nThe important boundary is simple: the `WebView` presents " +
      "state; the **Rust core** owns secrets, files, storage, provider calls, and tool execution " +
      "[according to Tauri's security guidance](https://v2.tauri.app/security/).",
    toolInvocations: [
      {
        ordinal: 0,
        toolName: "search_memory",
        arguments: { query: "bottie architecture boundary" },
        result: {
          output: {
            ok: true,
            result: {
              matches: [
                {
                  rank: 1,
                  excerpt: "Keep secrets, storage, provider calls, and tool execution inside the Rust core.",
                  provenance: {
                    sourceKind: "message",
                    conversationId: "preview-conversation",
                    conversationTitle: "Bottie architecture",
                    messageId: "preview-message",
                    role: "assistant",
                    createdAtMs: 1_776_000_000_000,
                  },
                },
              ],
            },
          },
          isError: false,
          createdAtMs: 2,
        },
        audit: {
          policy: "safe",
          approval: null,
          outcome: "success",
          durationMs: 18,
        },
        createdAtMs: 1,
      },
      {
        ordinal: 1,
        toolName: "web_search",
        arguments: { query: "Bottie local-first architecture" },
        result: {
          output: {
            ok: true,
            result: {
              providerId: "brave",
              results: [
                {
                  title: "Tauri security guidance",
                  url: "https://v2.tauri.app/security/",
                  snippet: "Keep privileged capabilities behind narrow native commands.",
                  publishedAt: null,
                },
              ],
            },
          },
          isError: false,
          createdAtMs: 4,
        },
        audit: {
          policy: "safe",
          approval: null,
          outcome: "success",
          durationMs: 24,
        },
        createdAtMs: 3,
      },
      {
        ordinal: 2,
        toolName: "web_fetch",
        arguments: { url: "https://v2.tauri.app/security/" },
        result: {
          output: {
            ok: true,
            result: {
              sourceUrl: "https://v2.tauri.app/security/",
              title: "Tauri security guidance",
              publishedAt: null,
              content: "Keep privileged capabilities behind narrow native commands and review their permissions.",
              untrusted: true,
            },
          },
          isError: false,
          createdAtMs: 6,
        },
        audit: {
          policy: "safe",
          approval: null,
          outcome: "success",
          durationMs: 31,
        },
        createdAtMs: 5,
      },
    ],
  },
];
