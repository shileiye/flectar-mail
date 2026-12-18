//! Repository for CalDAV tasks (VTODO) stored in `calendar_tasks`.
//!
//! Fork change C4: new table, new module. The VEVENT repo (`super::calendar`)
//! is untouched, so upstream changes there merge cleanly.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::calendar::todo::VTodo;
use crate::error::Result;
use crate::models::{CalendarTask, now_ms};

use super::parse_json_column;

const SELECT_COLUMNS: &str = "id, account_id, calendar_id, ical_uid, summary, \
    description, status, priority, percent_complete, starts_at, due_at, \
    due_all_day, completed_at, categories_json, sequence, is_local, \
    caldav_href, etag, ical_raw, dirty, deleted, reminders_json";

fn from_row(row: &Row<'_>) -> rusqlite::Result<CalendarTask> {
    let categories_json: Option<String> = row.get("categories_json")?;
    let categories: Vec<String> = categories_json
        .as_deref()
        .map(|json| parse_json_column(json, 14).unwrap_or_default())
        .unwrap_or_default();
    let reminders_json: Option<String> = row.get("reminders_json")?;
    let reminders: Vec<i64> = reminders_json
        .as_deref()
        .map(|json| parse_json_column(json, 21).unwrap_or_default())
        .unwrap_or_default();
    Ok(CalendarTask {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        calendar_id: row.get("calendar_id")?,
        uid: row.get("ical_uid")?,
        summary: row.get("summary")?,
        description: row.get("description")?,
        status: row
            .get::<_, Option<String>>("status")?
            .unwrap_or_else(|| "NEEDS-ACTION".into()),
        priority: row.get("priority")?,
        percent_complete: row.get("percent_complete")?,
        starts_at: row.get("starts_at")?,
        due_at: row.get("due_at")?,
        due_all_day: row.get::<_, i64>("due_all_day")? != 0,
        completed_at: row.get("completed_at")?,
        categories,
        reminders,
        editable: false,
    })
}

/// All live tasks for an account, optionally in one calendar, ordered by
/// due date (tasks without a due date last) then title.
pub fn list(
    conn: &Connection,
    account_id: i64,
    calendar_id: Option<i64>,
) -> Result<Vec<CalendarTask>> {
    let sql = format!(
        "SELECT {SELECT_COLUMNS} FROM calendar_tasks \
         WHERE account_id = ?1 AND deleted = 0 \
         AND (?2 IS NULL OR calendar_id = ?2) \
         ORDER BY (due_at IS NULL), due_at, summary"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![account_id, calendar_id], from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// One task by its local id, if it is not deleted.
pub fn get(conn: &Connection, id: i64) -> Result<Option<CalendarTask>> {
    let sql = format!("SELECT {SELECT_COLUMNS} FROM calendar_tasks WHERE id = ?1 AND deleted = 0");
    conn.query_row(&sql, params![id], from_row)
        .optional()
        .map_err(Into::into)
}

/// The sync row behind a task, used by the CalDAV pull/push layer.
#[derive(Debug, Clone)]
pub struct TaskSyncRow {
    pub task: CalendarTask,
    pub ical_uid: String,
    pub caldav_href: Option<String>,
    pub etag: Option<String>,
    pub ical_raw: Option<String>,
    pub sequence: i64,
    pub dirty: bool,
    pub deleted: bool,
}

fn from_sync_row(row: &Row<'_>) -> rusqlite::Result<TaskSyncRow> {
    Ok(TaskSyncRow {
        task: from_row(row)?,
        ical_uid: row.get("ical_uid")?,
        caldav_href: row.get("caldav_href")?,
        etag: row.get("etag")?,
        ical_raw: row.get("ical_raw")?,
        sequence: row.get("sequence")?,
        dirty: row.get::<_, i64>("dirty")? != 0,
        deleted: row.get::<_, i64>("deleted")? != 0,
    })
}

const SYNC_SELECT: &str = "id, account_id, calendar_id, ical_uid, summary, \
    description, status, priority, percent_complete, starts_at, due_at, \
    due_all_day, completed_at, categories_json, sequence, is_local, \
    caldav_href, etag, ical_raw, dirty, deleted, reminders_json";

/// href -> etag of every server-backed task in one calendar, used to skip
/// unchanged tasks on a pull and to detect removals.
pub fn hrefs_for_calendar(
    conn: &Connection,
    calendar_id: i64,
) -> Result<HashMap<String, Option<String>>> {
    let mut stmt = conn.prepare(
        "SELECT caldav_href, etag FROM calendar_tasks \
         WHERE calendar_id=?1 AND caldav_href IS NOT NULL",
    )?;
    let rows = stmt.query_map(params![calendar_id], |row| {
        Ok((
            row.get::<_, String>("caldav_href")?,
            row.get::<_, Option<String>>("etag")?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
}

/// Local tasks that still need to go up to their server.
pub fn dirty_rows(conn: &Connection, account_id: i64) -> Result<Vec<TaskSyncRow>> {
    let sql = format!(
        "SELECT {SYNC_SELECT} FROM calendar_tasks \
         WHERE account_id = ?1 AND dirty = 1 AND calendar_id IS NOT NULL"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![account_id], from_sync_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn categories_json(categories: &[String]) -> Option<String> {
    (!categories.is_empty()).then(|| serde_json::to_string(categories).unwrap_or_default())
}

fn reminders_json(reminders: &[i64]) -> String {
    serde_json::to_string(reminders).unwrap_or_else(|_| "[]".to_string())
}

/// Insert a task created locally, marked dirty so the next sync pushes it.
pub fn insert_local(
    conn: &Connection,
    task: &VTodo,
    account_id: i64,
    calendar_id: Option<i64>,
) -> Result<i64> {
    let now = now_ms();
    let raw = crate::calendar::todo::serialize_vtodo(task);
    conn.execute(
        "INSERT INTO calendar_tasks \
         (account_id, calendar_id, ical_uid, summary, description, status, priority, \
          percent_complete, starts_at, due_at, due_all_day, completed_at, categories_json, \
          sequence, is_local, ical_raw, dirty, deleted, created_at, updated_at, reminders_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1, ?15, 1, 0, ?16, ?16, ?17)",
        params![
            account_id,
            calendar_id,
            task.uid,
            task.summary,
            task.description,
            task.status.clone().unwrap_or_else(|| "NEEDS-ACTION".into()),
            task.priority.map(i64::from),
            task.percent_complete.map(i64::from),
            task.starts_at_ms,
            task.due_ms,
            i64::from(task.due_all_day),
            task.completed_ms,
            categories_json(&task.categories),
            task.sequence,
            raw,
            now,
            reminders_json(&task.reminders),
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Upsert a task pulled from a CalDAV server. Server rows are clean; a local
/// dirty edit is kept so an offline change is never lost to a pull.
pub fn upsert_from_server(
    conn: &Connection,
    account_id: i64,
    calendar_id: i64,
    href: &str,
    etag: Option<&str>,
    task: &VTodo,
    raw: &str,
) -> Result<()> {
    let now = now_ms();
    let status = task.status.clone().unwrap_or_else(|| "NEEDS-ACTION".into());
    let categories = categories_json(&task.categories);
    conn.execute(
        "INSERT INTO calendar_tasks \
         (account_id, calendar_id, ical_uid, summary, description, status, priority, \
          percent_complete, starts_at, due_at, due_all_day, completed_at, categories_json, \
          sequence, is_local, caldav_href, etag, ical_raw, dirty, deleted, created_at, updated_at, reminders_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?16, ?17, 0, 0, ?18, ?18, ?19) \
         ON CONFLICT(account_id, calendar_id, ical_uid) DO UPDATE SET \
          summary=excluded.summary, description=excluded.description, status=excluded.status, \
          priority=excluded.priority, percent_complete=excluded.percent_complete, \
          starts_at=excluded.starts_at, due_at=excluded.due_at, due_all_day=excluded.due_all_day, \
          completed_at=excluded.completed_at, categories_json=excluded.categories_json, \
          sequence=excluded.sequence, caldav_href=excluded.caldav_href, etag=excluded.etag, \
          ical_raw=excluded.ical_raw, updated_at=excluded.updated_at, deleted=0, \
          reminders_json=excluded.reminders_json \
          WHERE calendar_tasks.dirty = 0",
        params![
            account_id,
            calendar_id,
            task.uid,
            task.summary,
            task.description,
            status,
            task.priority.map(i64::from),
            task.percent_complete.map(i64::from),
            task.starts_at_ms,
            task.due_ms,
            i64::from(task.due_all_day),
            task.completed_ms,
            categories,
            task.sequence,
            href,
            etag,
            raw,
            now,
            reminders_json(&task.reminders),
        ],
    )?;
    Ok(())
}

/// Update an existing task from a local edit, marking it dirty.
pub fn update_local(conn: &Connection, id: i64, task: &VTodo) -> Result<()> {
    let now = now_ms();
    let raw = crate::calendar::todo::serialize_vtodo(task);
    conn.execute(
        "UPDATE calendar_tasks SET \
          summary=?2, description=?3, status=?4, priority=?5, percent_complete=?6, \
          starts_at=?7, due_at=?8, due_all_day=?9, completed_at=?10, categories_json=?11, \
          sequence=sequence+1, ical_raw=?12, dirty=1, updated_at=?13, reminders_json=?14 \
         WHERE id=?1 AND deleted=0",
        params![
            id,
            task.summary,
            task.description,
            task.status.clone().unwrap_or_else(|| "NEEDS-ACTION".into()),
            task.priority.map(i64::from),
            task.percent_complete.map(i64::from),
            task.starts_at_ms,
            task.due_ms,
            i64::from(task.due_all_day),
            task.completed_ms,
            categories_json(&task.categories),
            raw,
            now,
            reminders_json(&task.reminders),
        ],
    )?;
    Ok(())
}

/// Mark a task deleted locally. If it never reached a server the caller may
/// hard-delete it instead; this keeps the tombstone for a later DELETE push.
pub fn soft_delete(conn: &Connection, id: i64) -> Result<()> {
    let now = now_ms();
    conn.execute(
        "UPDATE calendar_tasks SET deleted=1, dirty=1, updated_at=?2 WHERE id=?1",
        params![id, now],
    )?;
    Ok(())
}

/// Remove a task that never reached a server (no href): no DELETE needed.
pub fn remove_never_synced(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM calendar_tasks WHERE id=?1 AND caldav_href IS NULL",
        params![id],
    )?;
    Ok(())
}

/// A pushed task reached its server: clear dirty and store the new href/etag.
pub fn mark_synced(
    conn: &Connection,
    id: i64,
    href: &str,
    etag: Option<&str>,
    raw: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE calendar_tasks SET dirty=0, caldav_href=?2, etag=?3, ical_raw=?4 \
         WHERE id=?1",
        params![id, href, etag, raw],
    )?;
    Ok(())
}

/// A deleted task was accepted by the server: drop the tombstone entirely.
pub fn remove_synced(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM calendar_tasks WHERE id=?1", params![id])?;
    Ok(())
}

/// Remove tasks previously pulled from a calendar that no longer has a
/// VTODO component set (or was disabled), so they stop appearing.
pub fn clear_calendar(conn: &Connection, account_id: i64, calendar_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM calendar_tasks WHERE account_id=?1 AND calendar_id=?2 AND is_local=0",
        params![account_id, calendar_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil;

    fn db() -> rusqlite::Connection {
        // Applies the standalone calendar schema, including calendar_016_tasks.
        let c = testutil::calendar_conn();
        // A calendar must belong to a connection of the same account (trigger
        // calendar_connection_account_insert). Calendar 5 is the target of the
        // server-upsert test.
        c.execute(
            "INSERT INTO calendar_connections (id, account_id, kind, base_url) \
             VALUES (9, 1, 'generic', 'https://dav.example/')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO calendars (id, account_id, connection_id, url) \
             VALUES (5, 1, 9, 'https://dav.example/tasks/')",
            [],
        )
        .unwrap();
        c
    }

    #[test]
    fn insert_list_update_and_soft_delete() {
        let c = db();
        let mut t = VTodo {
            uid: "t1@x".into(),
            summary: Some("Task one".into()),
            status: Some("NEEDS-ACTION".into()),
            ..VTodo::default()
        };
        t.due_ms = Some(1_700_000_000_000);
        let id = insert_local(&c, &t, 1, None).unwrap();
        assert_eq!(dirty_rows(&c, 1).unwrap().len(), 0); // local-only: no calendar

        let listed = list(&c, 1, None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].summary.as_deref(), Some("Task one"));
        assert_eq!(listed[0].status, "NEEDS-ACTION");

        t.status = Some("COMPLETED".into());
        t.completed_ms = Some(1_700_000_100_000);
        update_local(&c, id, &t).unwrap();
        let listed = list(&c, 1, None).unwrap();
        assert_eq!(listed[0].status, "COMPLETED");
        assert_eq!(listed[0].completed_at, Some(1_700_000_100_000));

        soft_delete(&c, id).unwrap();
        assert!(list(&c, 1, None).unwrap().is_empty());
    }

    #[test]
    fn server_upsert_does_not_clobber_a_dirty_edit() {
        let c = db();
        let t = VTodo {
            uid: "srv@x".into(),
            summary: Some("Server".into()),
            ..VTodo::default()
        };
        upsert_from_server(&c, 1, 5, "/cal/tasks/srv.ics", Some("e1"), &t, "raw1").unwrap();
        let rows = list(&c, 1, Some(5)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].summary.as_deref(), Some("Server"));
        // A local edit makes the row dirty and holds the user's text.
        let local_id = rows[0].id;
        let mut local = t.clone();
        local.summary = Some("Local edit".into());
        update_local(&c, local_id, &local).unwrap();
        // A fresh server copy must not overwrite that pending local edit.
        let mut server_v2 = t.clone();
        server_v2.summary = Some("Server v2".into());
        upsert_from_server(
            &c,
            1,
            5,
            "/cal/tasks/srv.ics",
            Some("e2"),
            &server_v2,
            "raw2",
        )
        .unwrap();
        let rows = list(&c, 1, Some(5)).unwrap();
        assert_eq!(rows[0].summary.as_deref(), Some("Local edit"));
    }
}
