-- CalDAV task lists (VTODO). One row per task, synced with a calendar
-- collection whose supported-calendar-component-set includes VTODO (this is
-- how Synology Calendar exposes its tasks). Kept in its own table so the
-- VEVENT path is untouched; see docs/FORK_REBASE_LOG.md (fork change C2).

-- Idempotent: a pre-merge fork profile was already at user_version 16 with
-- this exact table (the task migration used to be 015). The upstream merge
-- moved it to 016, so that profile re-runs this step on upgrade. IF NOT
-- EXISTS keeps its 32 existing tasks and every index intact.
CREATE TABLE IF NOT EXISTS calendar_tasks (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL,
  calendar_id INTEGER REFERENCES calendars(id) ON DELETE SET NULL,
  ical_uid TEXT NOT NULL,
  summary TEXT,
  description TEXT,
  status TEXT NOT NULL DEFAULT 'NEEDS-ACTION',
  priority INTEGER,
  percent_complete INTEGER,
  starts_at INTEGER,
  due_at INTEGER,
  due_all_day INTEGER NOT NULL DEFAULT 0 CHECK (due_all_day IN (0, 1)),
  completed_at INTEGER,
  categories_json TEXT,
  sequence INTEGER NOT NULL DEFAULT 0,
  is_local INTEGER NOT NULL DEFAULT 0 CHECK (is_local IN (0, 1)),
  caldav_href TEXT,
  etag TEXT,
  ical_raw TEXT,
  dirty INTEGER NOT NULL DEFAULT 0 CHECK (dirty IN (0, 1)),
  deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE(account_id, calendar_id, ical_uid)
);

CREATE INDEX IF NOT EXISTS idx_tasks_account_calendar ON calendar_tasks(account_id, calendar_id);
CREATE INDEX IF NOT EXISTS idx_tasks_dirty ON calendar_tasks(account_id, dirty);

-- The same pre-merge profile skipped upstream's 015 index migration (its
-- user_version was already 16), so bring those indexes up to date here.
-- All statements are idempotent and no-ops on a freshly created database.
CREATE INDEX IF NOT EXISTS idx_events_account ON calendar_events(account_id);
CREATE INDEX IF NOT EXISTS idx_message_calendars_account ON message_calendars(account_id);
DROP INDEX IF EXISTS idx_calendar_starts;
CREATE INDEX IF NOT EXISTS idx_events_span ON calendar_events(starts_at, ends_at);
CREATE INDEX IF NOT EXISTS idx_events_repeating ON calendar_events(starts_at)
  WHERE rrule IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_events_series_occurrences
  ON calendar_events(calendar_id, series_master_id)
  WHERE series_master_id IS NOT NULL AND deleted = 0;
