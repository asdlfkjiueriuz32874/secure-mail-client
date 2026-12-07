// Konversationsansicht (Feature 33), gemeinsam für Mailbox und
// Einstellungen. Werte liegen im Tresor; Standard aus (Einzelnachrichten)
// und, wenn eingeschaltet, Konversationen anfangs zugeklappt (#136).
import * as api from "./api";

export const conversation = $state({ on: false, expanded: false });

export async function loadConversation(): Promise<void> {
  try {
    conversation.on = (await api.conversationViewGet()) === true;
  } catch {
    // gesperrt oder nicht verfügbar: Einzelnachrichten
    conversation.on = false;
  }
  try {
    conversation.expanded = (await api.conversationExpandGet()) === true;
  } catch {
    conversation.expanded = false;
  }
}

export async function setConversation(on: boolean): Promise<void> {
  conversation.on = (await api.conversationViewSet(on)) === true;
}

export async function setConversationExpanded(on: boolean): Promise<void> {
  conversation.expanded = (await api.conversationExpandSet(on)) === true;
}
