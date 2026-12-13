import { openUrl } from "@tauri-apps/plugin-opener";
import { getGoogleChatMessages, googleChatOpenLink } from "@/lib/commands";
import type { ChatProvider } from "@/features/chat/provider";

/** Google Chat as a chat-board provider: https chat.google.com links, cached reads. */
export const googleChatProvider: ChatProvider = {
  name: "Google Chat",
  openLabel: "Open in Google Chat",
  open: async (conversationId) => {
    try {
      await openUrl(await googleChatOpenLink(conversationId));
    } catch {
      /* sanitized: nothing to open just no-ops */
    }
  },
  loadMessages: (conversationId) => getGoogleChatMessages(conversationId),
};
