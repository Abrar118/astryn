-- Google Calendar cache (read-only). The OAuth client id, account email and
-- granted scopes live in `settings`; the client secret and refresh token live
-- in the OS keychain.
CREATE TABLE google_calendars (
  id             TEXT PRIMARY KEY,       -- Calendar API calendar id
  name           TEXT NOT NULL,
  color          TEXT,                   -- #rrggbb or NULL
  is_primary     INTEGER NOT NULL DEFAULT 0,
  access_role    TEXT,
  selected       INTEGER NOT NULL DEFAULT 0,  -- shown in Astryn (the primary starts selected)
  sync_token     TEXT,                   -- events.list nextSyncToken for incremental sync
  full_synced_at TEXT                    -- when the window was last read in full (RFC 3339)
);

CREATE TABLE google_events (
  calendar_id    TEXT NOT NULL REFERENCES google_calendars(id) ON DELETE CASCADE,
  id             TEXT NOT NULL,          -- event (instance) id; recurring events are expanded
  title          TEXT NOT NULL,
  description    TEXT,                   -- plain text
  location       TEXT,
  html_link      TEXT,                   -- https Google link, "Open in Google Calendar"
  meet_link      TEXT,
  all_day        INTEGER NOT NULL,
  start_at       TEXT NOT NULL,          -- timed: UTC RFC 3339; all-day: YYYY-MM-DD
  end_at         TEXT NOT NULL,          -- timed: UTC RFC 3339; all-day: exclusive YYYY-MM-DD
  start_day      TEXT NOT NULL,          -- first Asia/Dhaka day touched
  end_day        TEXT NOT NULL,          -- last Asia/Dhaka day touched (inclusive)
  attendee_count INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (calendar_id, id)
);
CREATE INDEX idx_google_events_days ON google_events(start_day, end_day);
