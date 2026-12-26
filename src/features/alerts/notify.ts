import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";

/** Show desktop notifications, asking the OS for permission the first time. */
export async function notify(items: { title: string; body: string }[]): Promise<void> {
  try {
    let granted = await isPermissionGranted();
    if (!granted) granted = (await requestPermission()) === "granted";
    if (granted) for (const item of items) sendNotification(item);
  } catch {
    // Outside Tauri, or the OS refused: the Dashboard still shows everything.
  }
}
