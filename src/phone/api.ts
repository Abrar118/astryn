import type { ActivityStep, ChatEvent } from "../lib/chatActivity";
import type { NewsPage, NewsTopic, StoryView } from "../lib/newsTypes";

export type { NewsPage, NewsTopic, StoryView };

export const REQUEST_TIMEOUT_MS = 15_000;
export const APPROVAL_TIMEOUT_MS = 150_000;

export class Unreachable extends Error {
  constructor(message = "Your PC is off, asleep or not on Tailscale.") {
    super(message);
    this.name = "Unreachable";
  }
}

export class SignedOut extends Error {
  constructor(message = "Sign in required.") {
    super(message);
    this.name = "SignedOut";
  }
}

export class Conflict extends Error {
  readonly text: string;

  constructor(text: string) {
    super(text);
    this.name = "Conflict";
    this.text = text;
  }
}

export class Failed extends Error {
  readonly status: number;

  constructor(status: number, message = "Request failed.") {
    super(message);
    this.name = "Failed";
    this.status = status;
  }
}

export interface OkResponse {
  ok: true;
}

export interface AssistantStatus {
  enabled: boolean;
  configured: boolean;
  router: "off" | "ready" | "down" | "unauthorized" | "error";
  ourModel: string | null;
  ourModelLoaded: boolean;
  otherModel: string | null;
}

export interface PhoneState {
  assistant: AssistantStatus;
  pendingApprovals: number;
  vapidPublicKey: string | null;
  notifications: boolean;
  /** An answer to a phone message is still being written. */
  chatBusy?: boolean;
  /** Whether the News module is turned on on the PC. */
  news?: boolean;
}

export interface BriefRow {
  day: string;
  content: string;
  byModel: boolean;
  createdAt: string;
}

export type ItemSource = "ticket" | "meeting" | "pr" | "mail" | "chat";
export type TriagePriority = "urgent" | "today" | "later" | "ignore";

export interface RankedItem {
  key: string;
  version: string;
  source: ItemSource;
  context: string;
  title: string;
  detail: string;
  rank: number;
  sortAt: string;
  priority: TriagePriority | null;
  reason: string | null;
  action: string | null;
  labelled: boolean | null;
}

export interface ChannelView {
  id: number;
  name: string;
  purpose: string;
  lastMessage: string | null;
  lastRole: string | null;
  lastAt: string | null;
  unread: boolean;
}

export interface ChannelBody {
  name: string;
  purpose?: string;
}

export interface MessageRow {
  id: number;
  role: string;
  content: string;
  createdAt: string;
  activity?: ActivityStep[] | null;
  contextUsed?: number | null;
  contextMax?: number | null;
}

export interface ChatBody {
  text: string;
  channelId: number;
}

export interface ApprovalRow {
  id: number;
  kind: string;
  payload: string;
  summary: string;
  status: string;
  result: string | null;
  createdAt: string;
  decidedAt: string | null;
}

export interface ApprovalView extends ApprovalRow {
  digest: string;
}

export type ApprovalDecision =
  | { decision: "approve"; digest: string }
  | { decision: "reject" };

export interface ReminderRow {
  id: number;
  text: string;
  dueAt: string;
  notifiedAt: string | null;
  doneAt: string | null;
  createdAt: string;
}

export type PhoneSseEvent =
  | { event: "chat-text"; data: { channelId: number; delta: string } }
  | { event: "chat-activity"; data: { channelId: number; event: ChatEvent } }
  | { event: "chat-done"; data: { channelId: number } }
  | { event: "chat-error"; data: { channelId: number; error: string } }
  | { event: "approvals"; data: Record<string, never> }
  | { event: "brief"; data: Record<string, never> }
  | { event: "news"; data: Record<string, never> }
  | { event: "resync"; data: Record<string, never> };

export type HttpMethod = "GET" | "POST" | "DELETE";

async function readErrorText(resp: Response): Promise<string> {
  let raw = "";
  try {
    raw = await resp.text();
  } catch {
    return resp.statusText || "";
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return resp.statusText || "";
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (
      parsed &&
      typeof parsed === "object" &&
      "error" in parsed &&
      typeof (parsed as { error: unknown }).error === "string"
    ) {
      return (parsed as { error: string }).error;
    }
  } catch {
    // Non-JSON error body; fall through to raw text.
  }
  return trimmed;
}

export async function request<T>(
  method: HttpMethod,
  path: string,
  body?: unknown,
  timeoutMs: number = REQUEST_TIMEOUT_MS,
): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);

  const init: RequestInit = {
    method,
    credentials: "same-origin",
    signal: controller.signal,
  };
  if (method !== "GET") {
    init.headers = { "Content-Type": "application/json" };
    init.body = JSON.stringify(body ?? {});
  }

  let resp: Response;
  try {
    resp = await fetch(path, init);
  } catch {
    throw new Unreachable();
  } finally {
    clearTimeout(timer);
  }

  if (!resp.ok) {
    const text = await readErrorText(resp);
    if (resp.status === 401) {
      throw new SignedOut(text || "Sign in required.");
    }
    if (resp.status === 409) {
      throw new Conflict(text || "Conflict.");
    }
    throw new Failed(resp.status, text || "Request failed.");
  }

  try {
    return (await resp.json()) as T;
  } catch {
    throw new Failed(resp.status, "Invalid response from your PC.");
  }
}

export function pairPhone(code: string, name: string): Promise<OkResponse> {
  return request<OkResponse>("POST", "/api/pair", { code, name });
}

export function getState(): Promise<PhoneState> {
  return request<PhoneState>("GET", "/api/state");
}

export interface WorkRow {
  title: string;
  note: string;
  url: string;
  late: boolean;
}

export interface Work {
  review?: WorkRow[];
  mine?: WorkRow[];
  tickets?: WorkRow[];
  tasks?: WorkRow[];
  errors?: string[];
}

export function getWork(): Promise<Work> {
  return request<Work>("GET", "/api/work");
}

export function getBrief(): Promise<BriefRow | null> {
  return request<BriefRow | null>("GET", "/api/brief");
}

export function getAttention(): Promise<RankedItem[]> {
  return request<RankedItem[]>("GET", "/api/attention");
}

export function labelAttention(itemKey: string, urgent: boolean): Promise<OkResponse> {
  return request<OkResponse>("POST", "/api/attention/label", { itemKey, urgent });
}

export function getChannels(): Promise<ChannelView[]> {
  return request<ChannelView[]>("GET", "/api/channels");
}

export function createChannel(body: ChannelBody): Promise<ChannelView> {
  return request<ChannelView>("POST", "/api/channels", body);
}

export function updateChannel(id: number, body: ChannelBody): Promise<ChannelView> {
  return request<ChannelView>("POST", `/api/channels/${id}`, body);
}

export function deleteChannel(id: number): Promise<OkResponse> {
  return request<OkResponse>("DELETE", `/api/channels/${id}`, {});
}

export function markChannelRead(id: number): Promise<OkResponse> {
  return request<OkResponse>("POST", `/api/channels/${id}/read`, {});
}

export function getChat(channelId: number): Promise<MessageRow[]> {
  return request<MessageRow[]>("GET", `/api/chat?channel=${encodeURIComponent(String(channelId))}`);
}

export function sendChat(text: string, channelId: number): Promise<OkResponse> {
  const payload: ChatBody = { text, channelId };
  return request<OkResponse>("POST", "/api/chat", payload);
}

export function cancelChat(): Promise<OkResponse> {
  return request<OkResponse>("POST", "/api/chat/cancel", {});
}

export function getApprovals(): Promise<ApprovalView[]> {
  return request<ApprovalView[]>("GET", "/api/approvals");
}

export function decideApproval(id: number, body: ApprovalDecision): Promise<ApprovalRow> {
  return request<ApprovalRow>("POST", `/api/approvals/${id}`, body, APPROVAL_TIMEOUT_MS);
}

export function getReminders(): Promise<ReminderRow[]> {
  return request<ReminderRow[]>("GET", "/api/reminders");
}

export function completeReminder(id: number): Promise<OkResponse> {
  return request<OkResponse>("POST", `/api/reminders/${id}/done`, {});
}

export function savePush(endpoint: string): Promise<OkResponse> {
  return request<OkResponse>("POST", "/api/push", { endpoint });
}

export function clearPush(): Promise<OkResponse> {
  return request<OkResponse>("DELETE", "/api/push", {});
}

export function logoutPhone(): Promise<OkResponse> {
  return request<OkResponse>("POST", "/api/logout", {});
}

export function getNews(
  topic: NewsTopic | null,
  saved: boolean,
  offset: number,
): Promise<NewsPage> {
  const params = new URLSearchParams();
  if (topic) {
    params.set("topic", topic);
  }
  if (saved) {
    params.set("saved", "1");
  }
  if (offset > 0) {
    params.set("offset", String(offset));
  }
  const qs = params.toString();
  return request<NewsPage>("GET", qs ? `/api/news?${qs}` : "/api/news");
}

export function saveNews(id: number, saved: boolean): Promise<OkResponse> {
  return request<OkResponse>("POST", `/api/news/${id}/save`, { saved });
}

export function summariseNews(id: number): Promise<StoryView> {
  return request<StoryView>("POST", `/api/news/${id}/summary`, {}, APPROVAL_TIMEOUT_MS);
}

export function refreshNews(): Promise<{ started: boolean }> {
  return request<{ started: boolean }>("POST", "/api/news/refresh", {});
}
