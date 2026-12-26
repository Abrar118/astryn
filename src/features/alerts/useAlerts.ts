import { useEffect, useState } from "react";
import { useGitlabMrs } from "@/lib/gitlabQueries";
import { useGoogleChatCatchup, useGoogleEvents } from "@/lib/googleQueries";
import { useGithubPrs } from "@/lib/queries";
import { useTasks, useViewer } from "@/lib/taskQueries";
import { useWhatsappAccounts } from "@/lib/whatsappQueries";
import { addDays, dhakaToday } from "@/lib/dates";
import { diffAlerts, summarize, type AlertSources, type Seen } from "./alerts";
import { notify } from "./notify";
import { chatAlerts, meetingAlerts, prAlerts, ticketAlerts, whatsappAlerts } from "./sources";

const SEEN_KEY = "astryn.alerts.seen";
const TICK_MS = 30_000;

function loadSeen(): Seen {
  try {
    return JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}") as Seen;
  } catch {
    return {};
  }
}

/** Raise a desktop notification when something new starts needing the user. */
export function useAlerts() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), TICK_MS);
    return () => window.clearInterval(timer);
  }, []);
  const today = dhakaToday(now);

  const github = useGithubPrs().data;
  const gitlab = useGitlabMrs().data;
  const chat = useGoogleChatCatchup().data;
  const issues = useTasks({}).data;
  const { viewerIds } = useViewer();
  const events = useGoogleEvents({ start: today, end: addDays(today, 1) }).data;
  const whatsapp = useWhatsappAccounts().data;

  const sources: AlertSources = {
    github: github && prAlerts(github.prs, "PR"),
    gitlab: gitlab && prAlerts(gitlab.prs, "MR"),
    chat: chat && chatAlerts(chat),
    tickets: issues && viewerIds.length > 0 ? ticketAlerts(issues, viewerIds) : undefined,
    meetings: events && meetingAlerts(events, now),
    whatsapp: whatsapp && whatsappAlerts(whatsapp),
  };
  // Run only when the set of keys changes, not on every render.
  const signature = JSON.stringify(Object.entries(sources).map(([name, a]) => [name, a?.map((x) => x.key)]));

  useEffect(() => {
    const { fresh, seen } = diffAlerts(loadSeen(), sources);
    try {
      localStorage.setItem(SEEN_KEY, JSON.stringify(seen));
    } catch {
      return; // Without storage every run would look new.
    }
    if (fresh.length > 0) void notify(summarize(fresh));
  }, [signature]);
}
