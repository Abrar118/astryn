import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { syncOnFocus } from "./liveSync";
import { useGitlabStatus, useGitlabSync } from "./gitlabQueries";
import { useGmailSync, useGoogleCalendarSync, useGoogleChatSync, useGoogleReady } from "./googleQueries";
import { useGithubStatus, useGithubSync, useNotifications, useSlackStatus, useSlackSync, useTeamsStatus, useTeamsSync } from "./queries";

/**
 * Keep the sources behind the Dashboard, assistant and notifications fresh from app start,
 * not only while their own page is open. The pages use the same query keys, so
 * nothing syncs twice. (Linear and Jira already run from the app shell.)
 */
export function useBackgroundSync() {
  const qc = useQueryClient();
  useEffect(() => syncOnFocus(qc), [qc]);
  const github = useGithubStatus().data?.state;
  useGithubSync(github === "connected" || github === "unverified");
  const gitlab = useGitlabStatus().data?.state;
  useGitlabSync(gitlab === "connected" || gitlab === "unverified");
  const slack = useSlackStatus().data?.state;
  useSlackSync(slack === "connected" || slack === "unverified");
  const teams = useTeamsStatus().data?.state;
  useTeamsSync(teams === "connected" || teams === "unverified");
  useGmailSync(useGoogleReady("gmail").ready);
  useGoogleChatSync(useGoogleReady("google-chat").ready);
  useGoogleCalendarSync();
  // The Dashboard only reads these from the cache; Linear's sync refreshes them.
  useNotifications();
}
