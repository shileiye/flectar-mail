-- Fork change C10: per-task reminders (minutes before DUE), stored as JSON
-- and mirrored into VTODO VALARMs when pushed to the CalDAV server.
ALTER TABLE calendar_tasks ADD COLUMN reminders_json TEXT NOT NULL DEFAULT '[]';
