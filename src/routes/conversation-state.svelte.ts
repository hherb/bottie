/** Reactive durable-conversation state kept separate from provider orchestration. */

import { conversationTitle, nextResponseRating } from "#lib/chat.ts";
import type { Message } from "#lib/presentation.ts";
import { applyAttachmentProcessingUpdate } from "#lib/attachment.ts";
import { setConversationMemoryExcluded } from "#lib/conversation-memory.ts";
import { forgetConversation } from "#lib/conversation-forget.ts";
import {
  addConversationAttachments,
  appendConversationMessage,
  branchConversationMessage,
  clearLastOpenConversation,
  createConversation,
  deleteConversation,
  deleteGeneratedAsset,
  exportGeneratedAsset,
  listConversations,
  loadConversation,
  loadLastOpenConversation,
  openGeneratedAsset,
  rateConversationResponse,
  removeConversationAttachment,
  removeConversationMessageAttachment,
  renameConversation,
  restoreConversation,
  searchConversations,
  selectConversationBranch,
  setConversationArchived,
  storageErrorFromUnknown,
  storedAttachmentToPresentation,
  type ConversationBranch,
  type ConversationSearchResult,
  type ConversationSummary,
  type ProviderRunContext,
  type ResponseRating,
  type StorageError,
  type StoredConversation,
  type StoredAttachment,
  type GeneratedAssetActionOutcome,
} from "#lib/storage.ts";

import { storedMessageToPresentation } from "./conversation-presentation";
import { BackupState } from "./backup-state.svelte";

/** Presentation and native request identity produced by one branch fork. */
export type BranchedGeneration = {
  messages: Message[];
  context: ProviderRunContext;
};

/** Owns native conversation navigation, persistence, and presentation reconstruction. */
export class ConversationState {
  conversations = $state<ConversationSummary[]>([]);
  activeConversationId = $state<string | null>(null);
  branches = $state<ConversationBranch[]>([]);
  currentBranchId = $state<string | null>(null);
  conversationAttachments = $state<import("#lib/presentation.ts").Attachment[]>([]);
  storageError = $state<StorageError | null>(null);
  isManaging = $state(false);
  searchQuery = $state("");
  searchResults = $state<ConversationSearchResult[]>([]);
  isSearching = $state(false);
  /** Export, backup and restore runs and their Settings feedback. */
  backups: BackupState = new BackupState(this);

  private searchSequence = 0;
  /** Bumped by every conversation load so a slower, superseded load cannot replace a newer selection. */
  private openSequence = 0;
  /** Conversation the newest `open` or `openSearchResult` call is loading. */
  private openingConversationId: string | null = null;

  /** Loads navigation and returns the exact durable profile selection. */
  async initialize(): Promise<Message[]> {
    try {
      const [conversations, selected] = await Promise.all([listConversations(), loadLastOpenConversation()]);
      this.conversations = conversations;
      if (!selected) {
        this.activeConversationId = null;
        this.branches = [];
        this.currentBranchId = null;
        return [];
      }
      return this.applyConversation(selected);
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return [];
    }
  }

  /** Opens one persisted conversation and returns its presentation messages. */
  async open(conversationId: string): Promise<Message[] | null> {
    const sequence = ++this.openSequence;
    this.openingConversationId = conversationId;
    try {
      const conversation = await loadConversation(conversationId);
      if (sequence !== this.openSequence) return null;
      this.storageError = null;
      return this.applyConversation(conversation);
    } catch (error) {
      if (sequence !== this.openSequence) return null;
      this.storageError = storageErrorFromUnknown(error);
      return null;
    }
  }

  /** Opens the exact preserved branch returned by native conversation search. */
  async openSearchResult(result: ConversationSearchResult): Promise<Message[] | null> {
    if (this.isManaging) return null;
    this.isManaging = true;
    const sequence = ++this.openSequence;
    this.openingConversationId = result.conversationId;
    try {
      let conversation = await loadConversation(result.conversationId);
      if (conversation.currentBranchId !== result.branchId) {
        conversation = await selectConversationBranch(result.conversationId, result.branchId);
      }
      if (sequence !== this.openSequence) return null;
      this.storageError = null;
      return this.applyConversation(conversation);
    } catch (error) {
      if (sequence !== this.openSequence) return null;
      this.storageError = storageErrorFromUnknown(error);
      return null;
    } finally {
      this.isManaging = false;
    }
  }

  /** Runs one bounded native search while discarding results from superseded queries. */
  async search(query: string): Promise<void> {
    this.searchQuery = query;
    const sequence = ++this.searchSequence;
    if (!query.trim()) {
      this.searchResults = [];
      this.isSearching = false;
      return;
    }
    this.isSearching = true;
    try {
      const results = await searchConversations(query);
      if (sequence !== this.searchSequence) return;
      this.searchResults = results;
      this.storageError = null;
    } catch (error) {
      if (sequence !== this.searchSequence) return;
      this.searchResults = [];
      this.storageError = storageErrorFromUnknown(error);
    } finally {
      if (sequence === this.searchSequence) this.isSearching = false;
    }
  }

  /** Empties the search and discards any search still running, whose results would describe replaced data. */
  clearSearch(): void {
    this.searchSequence += 1;
    this.searchQuery = "";
    this.searchResults = [];
    this.isSearching = false;
  }

  /** Clears the conversation list and selection from view, for data that may no longer exist after a restore. */
  clearSelection(): void {
    this.conversations = [];
    this.activeConversationId = null;
    this.branches = [];
    this.currentBranchId = null;
    this.conversationAttachments = [];
  }

  /** Forks a visible user request and returns the new selected lineage plus generation context. */
  async branchFromUserMessage(messageId: string, text: string): Promise<BranchedGeneration | null> {
    if (!this.activeConversationId || this.isManaging) return null;
    this.isManaging = true;
    try {
      const result = await branchConversationMessage(this.activeConversationId, messageId, text);
      this.storageError = null;
      await this.refresh();
      return {
        messages: this.applyConversation(result.conversation),
        context: {
          conversationId: result.conversation.id,
          requestMessageId: result.requestMessageId,
        },
      };
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    } finally {
      this.isManaging = false;
    }
  }

  /** Selects one existing branch and returns its reconstructed presentation lineage. */
  async selectBranch(branchId: string): Promise<Message[] | null> {
    if (!this.activeConversationId || this.isManaging) return null;
    this.isManaging = true;
    try {
      const conversation = await selectConversationBranch(this.activeConversationId, branchId);
      this.storageError = null;
      return this.applyConversation(conversation);
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    } finally {
      this.isManaging = false;
    }
  }

  /** Toggles one durable assistant-response rating through the native storage boundary. */
  async rateResponse(messages: Message[], responseId: number, selected: ResponseRating): Promise<void> {
    const response = messages.find((message) => message.id === responseId && message.role === "assistant");
    if (!this.activeConversationId || !response?.storageId || this.isManaging) return;
    this.isManaging = true;
    try {
      const rating = nextResponseRating(response.rating ?? null, selected);
      const stored = await rateConversationResponse(this.activeConversationId, response.storageId, rating);
      response.rating = stored ?? undefined;
      this.storageError = null;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
    } finally {
      this.isManaging = false;
    }
  }

  /** Opens one selected generated image through the native default viewer. */
  async openGeneratedImage(assetId: string): Promise<GeneratedAssetActionOutcome | null> {
    try {
      const outcome = await openGeneratedAsset(assetId);
      this.storageError = null;
      return outcome;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    }
  }

  /** Exports one selected generated image through the Rust-owned Save dialog. */
  async exportGeneratedImage(assetId: string): Promise<GeneratedAssetActionOutcome | null> {
    try {
      const outcome = await exportGeneratedAsset(assetId);
      this.storageError = null;
      return outcome;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    }
  }

  /** Runs native-confirmed generated-image deletion and applies its selected lineage. */
  async deleteGeneratedImage(assetId: string): Promise<Message[] | null> {
    if (this.isManaging) return null;
    this.isManaging = true;
    try {
      const conversation = await deleteGeneratedAsset(assetId);
      if (!conversation) return null;
      this.storageError = null;
      await this.refresh();
      return this.applyConversation(conversation);
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    } finally {
      this.isManaging = false;
    }
  }

  /** Creates a conversation when needed and durably appends the submitted prompt. */
  async persistUserMessage(prompt: string, attachmentIds: string[]): Promise<ProviderRunContext | null> {
    try {
      let conversationId = this.activeConversationId;
      if (!conversationId) {
        const conversation = await createConversation(conversationTitle(prompt));
        this.applyConversation(conversation);
        conversationId = conversation.id;
      }
      const stored = await appendConversationMessage(conversationId, prompt, attachmentIds);
      await this.refresh();
      return {
        conversationId,
        requestMessageId: stored.id,
      };
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    }
  }

  /** Detaches one visible message attachment while retaining its native content for deduplication. */
  async removeMessageAttachment(messages: Message[], messageId: string, attachmentId: string): Promise<void> {
    if (!this.activeConversationId || this.isManaging) return;
    const message = messages.find((candidate) => candidate.storageId === messageId && candidate.role === "user");
    if (!message) return;
    this.isManaging = true;
    try {
      const stored = await removeConversationMessageAttachment(this.activeConversationId, messageId, attachmentId);
      message.attachments = stored.attachments.map(storedAttachmentToPresentation);
      this.storageError = null;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
    } finally {
      this.isManaging = false;
    }
  }

  /** Adds already retained content to the active conversation's branch-independent scope. */
  async addAttachmentsToConversation(attachmentIds: string[]): Promise<boolean> {
    if (!this.activeConversationId || this.isManaging) return false;
    this.isManaging = true;
    try {
      const stored = await addConversationAttachments(this.activeConversationId, attachmentIds);
      this.conversationAttachments = stored.map(storedAttachmentToPresentation);
      await this.refresh();
      this.storageError = null;
      return true;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return false;
    } finally {
      this.isManaging = false;
    }
  }

  /** Removes one branch-independent conversation association without deleting retained bytes. */
  async removeAttachmentFromConversation(attachmentId: string): Promise<void> {
    if (!this.activeConversationId || this.isManaging) return;
    this.isManaging = true;
    try {
      const stored = await removeConversationAttachment(this.activeConversationId, attachmentId);
      this.conversationAttachments = stored.map(storedAttachmentToPresentation);
      await this.refresh();
      this.storageError = null;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
    } finally {
      this.isManaging = false;
    }
  }

  /** Applies one path-free background result to matching conversation-scoped metadata. */
  applyAttachmentProcessingUpdate(update: StoredAttachment): void {
    this.conversationAttachments = applyAttachmentProcessingUpdate(this.conversationAttachments, update);
  }

  /** Reloads the completed native response identity and refreshes navigation after generation. */
  async refreshAfterGeneration(): Promise<Message[] | null> {
    const conversationId = this.activeConversationId;
    if (!conversationId) {
      await this.refresh();
      return null;
    }
    try {
      const conversation = await loadConversation(conversationId);
      const messages = this.applyConversation(conversation);
      await this.refresh();
      return messages;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return null;
    }
  }

  /** Clears the active identity and persists the intentional blank new-chat view. */
  async startNew(): Promise<void> {
    this.openSequence += 1;
    this.activeConversationId = null;
    this.branches = [];
    this.currentBranchId = null;
    this.conversationAttachments = [];
    this.backups.exportFeedback = null;
    this.backups.exportFailed = false;
    try {
      await clearLastOpenConversation();
      this.storageError = null;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
    }
  }

  /** Applies one reconstructed native conversation to durable navigation state. */
  private applyConversation(conversation: StoredConversation): Message[] {
    this.backups.exportFeedback = null;
    this.backups.exportFailed = false;
    this.activeConversationId = conversation.id;
    this.branches = conversation.branches;
    this.currentBranchId = conversation.currentBranchId;
    this.conversationAttachments = conversation.attachments.map(storedAttachmentToPresentation);
    return conversation.messages.map(storedMessageToPresentation);
  }

  /** Renames one active or archived conversation and refreshes navigation. */
  async rename(conversationId: string, title: string): Promise<boolean> {
    return this.performLifecycleAction(() => renameConversation(conversationId, title));
  }

  /** Moves one conversation into or out of the archive and reports whether the open thread closed. */
  async setArchived(conversationId: string, archived: boolean): Promise<boolean> {
    const succeeded = await this.performLifecycleAction(() => setConversationArchived(conversationId, archived));
    return succeeded && archived && this.close(conversationId);
  }

  /** Excludes or restores one conversation in native long-term memory without closing it. */
  async setMemoryExcluded(conversationId: string, excluded: boolean): Promise<boolean> {
    return this.performLifecycleAction(() => setConversationMemoryExcluded(conversationId, excluded));
  }

  /** Moves one conversation to recoverable trash and reports whether the open thread closed. */
  async delete(conversationId: string): Promise<boolean> {
    const succeeded = await this.performLifecycleAction(() => deleteConversation(conversationId));
    return succeeded && this.close(conversationId);
  }

  /** Restores one trashed conversation to the recent list. */
  async restore(conversationId: string): Promise<boolean> {
    return this.performLifecycleAction(() => restoreConversation(conversationId));
  }

  /** Permanently forgets one confirmed trashed conversation. */
  async forget(conversationId: string): Promise<boolean> {
    return this.performLifecycleAction(() => forgetConversation(conversationId));
  }

  /** Refreshes durable navigation without changing the open conversation. */
  private async refresh(): Promise<void> {
    try {
      this.conversations = await listConversations();
      this.storageError = null;
      if (this.searchQuery.trim()) await this.search(this.searchQuery);
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
    }
  }

  /**
   * Discards a load of `conversationId` still in flight, which would otherwise reopen it, and closes it if open.
   * Leaves a load of another conversation, opened while the lifecycle command ran, to finish. Reports whether it closed.
   */
  private close(conversationId: string): boolean {
    if (this.openingConversationId === conversationId) this.openSequence += 1;
    if (this.activeConversationId !== conversationId) return false;
    this.activeConversationId = null;
    return true;
  }

  /** Runs one narrow lifecycle command and keeps failures in the existing storage-error surface. */
  private async performLifecycleAction(action: () => Promise<unknown>): Promise<boolean> {
    if (this.isManaging) return false;
    this.isManaging = true;
    try {
      await action();
      await this.refresh();
      return true;
    } catch (error) {
      this.storageError = storageErrorFromUnknown(error);
      return false;
    } finally {
      this.isManaging = false;
    }
  }
}
