import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { syncOnFocus } from "./liveSync";
import { useGitlabStatus, useGitlabSync } from "./gitlabQueries";
import { useGoogleCalendarSync, useGoogleChatSync, useGoogleReady } from "./googleQueries";
import { useGithubStatus, useGithubSync } from "./queries";

/**
 * Keep the sources behind the Dashboard and notifications fresh from app start,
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
  useGoogleChatSync(useGoogleReady("google-chat").ready);
  useGoogleCalendarSync();
}
