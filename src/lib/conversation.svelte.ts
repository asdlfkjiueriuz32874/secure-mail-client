// Konversationsansicht (Feature 33), gemeinsam für Mailbox und
// Einstellungen. Wert liegt im Tresor; Standard aus (Einzelnachrichten).
import * as api from "./api";

export const conversation = $state({ on: false });

export async function loadConversation(): Promise<void> {
  try {
    conversation.on = (await api.conversationViewGet()) === true;
  } catch {
    // gesperrt oder nicht verfügbar: Einzelnachrichten
    conversation.on = false;
  }
}

export async function setConversation(on: boolean): Promise<void> {
  conversation.on = (await api.conversationViewSet(on)) === true;
}
