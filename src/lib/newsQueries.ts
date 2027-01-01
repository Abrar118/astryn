import { useEffect } from "react";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  getNewsStory,
  listNews,
  newsImage,
  newsStatus,
} from "./commands";
import type { NewsTopic } from "./newsTypes";
import { useModules } from "./modules";

export const NEWS_KEYS = {
  all: ["news"] as const,
  lists: ["news", "list"] as const,
  list: (topic: NewsTopic | null, saved: boolean, query: string) =>
    ["news", "list", { topic, saved, query }] as const,
  stories: ["news", "story"] as const,
  story: (id: number) => ["news", "story", id] as const,
  status: ["news", "status"] as const,
  image: (articleId: number) => ["news", "image", articleId] as const,
};

export function useNewsList(params: {
  topic: NewsTopic | null;
  saved: boolean;
  query: string;
}) {
  const on = useModules().isActive("news");
  const normalizedQuery = params.query.trim();
  return useInfiniteQuery({
    queryKey: NEWS_KEYS.list(params.topic, params.saved, normalizedQuery),
    queryFn: ({ pageParam }) =>
      listNews(
        params.topic,
        params.saved,
        pageParam,
        normalizedQuery ? normalizedQuery : null,
      ),
    initialPageParam: 0,
    getNextPageParam: (lastPage, allPages) => {
      if (!lastPage.more) {
        return undefined;
      }
      return allPages.reduce((sum, page) => sum + page.stories.length, 0);
    },
    enabled: on,
  });
}

export function useNewsStory(id: number | null) {
  const on = useModules().isActive("news");
  return useQuery({
    queryKey: NEWS_KEYS.story(id ?? -1),
    queryFn: () => getNewsStory(id!),
    enabled: on && id !== null,
  });
}

export function useNewsStatus() {
  const on = useModules().isActive("news");
  return useQuery({
    queryKey: NEWS_KEYS.status,
    queryFn: newsStatus,
    enabled: on,
  });
}

export function useNewsImage(articleId: number | null, enabled = true) {
  const on = useModules().isActive("news");
  return useQuery({
    queryKey: NEWS_KEYS.image(articleId ?? -1),
    queryFn: () => newsImage(articleId!),
    enabled: on && articleId !== null && enabled,
    staleTime: Infinity,
  });
}

/** Subscribes to the backend `news-changed` event and refreshes list/story/status queries. */
export function useNewsEvents(): void {
  const on = useModules().isActive("news");
  const qc = useQueryClient();
  useEffect(() => {
    if (!on) return;
    // Caught: outside a real Tauri webview (tests, plain `vite`) listen() rejects.
    const unlisten = listen("news-changed", () => {
      void qc.invalidateQueries({ queryKey: NEWS_KEYS.lists });
      void qc.invalidateQueries({ queryKey: NEWS_KEYS.stories });
      void qc.invalidateQueries({ queryKey: NEWS_KEYS.status });
    }).catch(() => undefined);
    return () => {
      void unlisten.then((stop) => stop?.());
    };
  }, [on, qc]);
}
