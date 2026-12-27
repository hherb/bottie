/** Development-only fixture for durable generated-image lineage presentation. */

import type { Message } from "#lib/presentation.ts";

import type { PageState } from "./page-state.svelte";

const IMAGE_EDIT_LINEAGE_PREVIEW_VALUE = "edit-lineage";

/** Reports whether a query explicitly requests the generated edit-lineage fixture. */
export function imagePreviewRequested(search: string): boolean {
  return [IMAGE_EDIT_LINEAGE_PREVIEW_VALUE, "moss"].includes(new URLSearchParams(search).get("image") ?? "");
}

/** Applies deterministic path-free generated image records to the disconnected browser preview. */
export function applyImagePreview(state: PageState, search: string): boolean {
  if (!imagePreviewRequested(search)) return false;
  if (new URLSearchParams(search).get("image") === "moss") {
    state.image.localImageAvailability = {
      modelId: "mlx-community/MOSS-Image-SFT-bf16",
      packageId: "mlx-community/MOSS-Image-SFT-bf16",
      runtimeId: "moss-image-mlx@external",
      license: "Apache-2.0",
      sourceRevision: "ea698e99312015505884559ebad94b4a5a0d0753",
      expectedDiskBytes: 27219783878,
      workerExpectedDiskBytes: 0,
      requiredMemoryBytes: 0,
      availability: "ready",
    };
    state.image.imageMode = true;
    state.image.setImageExecution("local");
    state.attachment.clear();
    state.prompt =
      '{"summary":{"caption":"A cream poster with the title BOTTIE"},"items":[],"bbox_coord_space":"abs_centralized","bbox_format":"yxyx"}';
    return true;
  }
  const commonAsset = {
    ordinal: 0,
    status: "completed" as const,
    mediaType: "image/png" as const,
    width: 2_048,
    height: 2_048,
    byteSize: 1_572_864,
    providerId: "qwen-image",
    modelId: "qwen-image-2.0-2026-03-03",
    execution: "cloud" as const,
    seed: null,
    errorCode: null,
    createdAtMs: 1_776_000_000_000,
    previewUrl: "/favicon.png",
  };
  const messages: Message[] = [
    {
      id: 1,
      storageId: "preview-edit-response",
      role: "assistant",
      content: "The requested edit is ready.",
      generatedAssets: [
        {
          ...commonAsset,
          id: "preview-edit",
          sources: [
            {
              ordinal: 0,
              sourceType: "attachment",
              sourceId: "preview-attachment-source",
              mediaType: "image/jpeg",
              width: 1_536,
              height: 2_688,
              byteSize: 4_096,
            },
            {
              ordinal: 1,
              sourceType: "generated_asset",
              sourceId: "preview-generated-source",
              mediaType: "image/png",
              width: 2_048,
              height: 2_048,
              byteSize: 1_572_864,
            },
          ],
        },
      ],
    },
    {
      id: 2,
      storageId: "preview-generation-response",
      role: "assistant",
      content: "The ordinary generated image has no edit ancestry.",
      generatedAssets: [{ ...commonAsset, id: "preview-generation", sources: [] }],
    },
  ];
  state.messages = messages;
  return true;
}
