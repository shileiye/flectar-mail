-- CalDAV task lists (VTODO). One row per task, synced with a calendar
-- collection whose supported-calendar-component-set includes VTODO (this is
-- how Synology Calendar exposes its tasks). Kept in its own table so the
-- VEVENT path is untouched; see docs/FORK_REBASE_LOG.md (fork change C2).

CREATE TABLE calendar_tasks (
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

CREATE INDEX idx_tasks_account_calendar ON calendar_tasks(account_id, calendar_id);
CREATE INDEX idx_tasks_dirty ON calendar_tasks(account_id, dirty);
