import { useWorkspace } from "@/lib/tabs";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import { useGoogleChatCatchup, useGoogleChatSync, useGoogleReady } from "@/lib/googleQueries";
import { CatchupBoard } from "@/features/chat/CatchupBoard";
import { googleChatProvider } from "./googleChatProvider";

/**
 * Google Chat catch-up: unread spaces, DMs and group chats, @mentions, and
 * threads you took part in. Read-only; replies happen in Google Chat.
 */
export function GoogleChatPage() {
  const { setActiveView } = useWorkspace();
  const { ready, needsReconnect, loaded, accounts } = useGoogleReady("google-chat");
  const { data: catchup } = useGoogleChatCatchup();
  const sync = useGoogleChatSync(ready);
  const account = accounts[0];

  return (
    <CatchupBoard
      provider={googleChatProvider}
      notConfigured={loaded && !ready}
      connectText={
        needsReconnect
          ? "Reconnect Google to grant read access to Google Chat."
          : "Sign in with Google to catch up on unread Google Chat spaces and DMs."
      }
      onConnect={() => {
        requestSettingsSection("google");
        setActiveView("settings");
      }}
      state={needsReconnect ? "unverified" : account?.state}
      subtitle={account?.email}
      catchup={catchup}
      sync={sync}
      sections={["mentions", "dms", "threads", "channels"]}
      sectionCopy={{
        dms: { title: "Chats", empty: "No unread DMs or group chats." },
        threads: { title: "Threads", empty: "No unread replies in threads you joined." },
        channels: { title: "Spaces", empty: "No unread spaces." },
      }}
    />
  );
}
