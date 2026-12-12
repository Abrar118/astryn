import { useQuery } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { ExternalLink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { getGdriveDocLink } from "@/lib/commands";

/** Only https links on a Google host are opened (Rust already filters; this is the second check). */
export function googleLink(link: string | null | undefined): string | null {
  if (!link) return null;
  try {
    const u = new URL(link);
    return u.protocol === "https:" && (u.hostname === "google.com" || u.hostname.endsWith(".google.com")) ? u.toString() : null;
  } catch {
    return null;
  }
}

/** Header button opening the selected Drive document in Google Docs. Renders nothing for a folder. */
export function OpenInGoogleDocs({ sourceId, path }: { sourceId: string; path: string }) {
  const { data } = useQuery({
    queryKey: ["gdrive-doc-link", sourceId, path],
    queryFn: () => getGdriveDocLink(sourceId, path),
  });
  const url = googleLink(data);
  if (!url) return null;
  return (
    <Button
      variant="ghost"
      size="sm"
      title="Open in Google Docs"
      onClick={() => openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"))}
    >
      <ExternalLink className="size-3.5" />
      Open in Google Docs
    </Button>
  );
}
