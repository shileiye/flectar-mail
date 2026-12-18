//! CalDAV task-list sync for VTODO collections, including Synology Calendar.
//!
//! Fork change C5. Synology Calendar exposes tasks as ordinary CalDAV
//! collections whose `supported-calendar-component-set` contains `VTODO`
//! (commonly under `/caldav/<user>/calendars/<name>/` or a `.../task/` path).
//! Nothing in the wire protocol is vendor-specific, so this module uses the
//! same WebDAV verbs as the VEVENT sync but a VTODO `comp-filter`, and keeps
//! all task state in the separate `calendar_tasks` table.
//!
//! The public functions take a `&dyn Transport`, so they are unit-testable
//! against canned responses exactly like the VEVENT path.

use std::collections::{HashMap, HashSet};

use crate::calendar::todo::{VTodo, parse_vtodos, serialize_vtodo};
use crate::db::repo;
use crate::error::Result;
use crate::models::{CalendarTask, now_ms};

use super::http::{DavAuth, DavResponse, HttpTransport, Transport};
use super::xml::{self, DavItem};
use crate::net::proxy::Owner;

/// Calendar-query: every VTODO in a collection (etags only). VTODO instead
/// of VEVENT is the only wire difference from the event sync.
pub fn report_todo_query() -> String {
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
     <c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
     <d:prop><d:getetag/></d:prop>\
     <c:filter><c:comp-filter name=\"VCALENDAR\">\
     <c:comp-filter name=\"VTODO\"/></c:comp-filter></c:filter>\
     </c:calendar-query>"
        .into()
}

/// calendar-multiget that also returns calendar-data (the .ics bodies).
pub fn report_todo_multiget(hrefs: &[String]) -> String {
    // Reuse the namespace-agnostic multiget builder; the filter is implicit
    // because the hrefs came from a VTODO query.
    xml::report_multiget(hrefs)
}

fn href_path(href: &str) -> String {
    match url::Url::parse(href) {
        Ok(u) => u.path().to_string(),
        Err(_) => href.to_string(),
    }
}

/// A VTODO-capable collection discovered from a PROPFIND multistatus.
#[derive(Debug, Clone)]
pub struct TodoCollection {
    pub url: String,
    pub display_name: Option<String>,
    pub read_only: bool,
}

/// Whether a discovered collection supports VTODO. Servers that omit
/// supported-calendar-component-set are assumed to support it (the same
/// convention the VEVENT discovery uses for absent component sets).
pub fn supports_vtodo(item: &DavItem) -> bool {
    if !item.is_calendar {
        return false;
    }
    if !item.saw_component_set {
        return true;
    }
    // A collection is a task list when its component set advertises VTODO.
    // Synology returns a VTODO-only set for its task collections.
    item.supports_vtodo
}

/// Extract the VTODO task lists from a PROPFIND response. `base` resolves
/// relative hrefs; a collection is read-only when the server says so.
pub fn todo_collections(body: &str, base: &str) -> Result<Vec<TodoCollection>> {
    let ms = xml::parse_multistatus(body)?;
    let mut out = Vec::new();
    for item in &ms.items {
        if !supports_vtodo(item) {
            continue;
        }
        let url = super::discovery::resolve(base, &item.href)?;
        out.push(TodoCollection {
            url,
            display_name: item.displayname.clone(),
            read_only: item
                .privileges
                .as_ref()
                .is_some_and(|p| !p.iter().any(|x| x == "write" || x == "write-content")),
        });
    }
    Ok(out)
}

/// Pull all tasks from one CalDAV collection into the local DB. Returns the
/// number of tasks inserted or updated.
pub async fn pull_collection(
    db: &crate::db::Db,
    t: &dyn Transport,
    account_id: i64,
    calendar_id: i64,
    calendar_url: &str,
) -> Result<usize> {
    let resp = t
        .request(
            "REPORT",
            calendar_url,
            Some("1"),
            &[],
            Some(report_todo_query()),
        )
        .await?;
    if !resp.ok() && resp.status != 207 {
        return Err(super::err(format!(
            "task calendar-query: HTTP {}",
            resp.status
        )));
    }
    let ms = xml::parse_multistatus(&resp.body)?;
    let mut changed: Vec<(String, Option<String>)> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    for item in &ms.items {
        let path = href_path(&item.href);
        if path.is_empty() || path == href_path(calendar_url) {
            continue;
        }
        if item.status == 404 {
            removed.push(path);
        } else {
            changed.push((path, item.etag.clone()));
        }
    }

    // Locally-known href->etag, so unchanged tasks are not re-fetched.
    let local: HashMap<String, Option<String>> = db
        .read(move |conn| repo::todo::hrefs_for_calendar(conn, calendar_id))
        .await?;
    let server_set: HashSet<&str> = changed.iter().map(|(h, _)| h.as_str()).collect();
    for href in local.keys() {
        if !server_set.contains(href.as_str()) {
            removed.push(href.clone());
        }
    }
    changed.retain(|(href, etag)| match local.get(href) {
        Some(stored) => etag.is_none() || stored != etag,
        None => true,
    });

    // Remove tasks the server no longer has (only ones that came from it).
    if !removed.is_empty() {
        db.write(move |conn| {
            for href in &removed {
                conn.execute(
                    "DELETE FROM calendar_tasks WHERE calendar_id=?1 AND caldav_href=?2 AND is_local=0",
                    rusqlite::params![calendar_id, href],
                )?;
            }
            Ok(())
        })
        .await?;
    }

    let mut count = 0;
    for batch in changed.chunks(MULTIGET_BATCH) {
        let hrefs: Vec<String> = batch.iter().map(|(h, _)| h.clone()).collect();
        let resp = t
            .request(
                "REPORT",
                calendar_url,
                Some("1"),
                &[],
                Some(report_todo_multiget(&hrefs)),
            )
            .await?;
        if !resp.ok() && resp.status != 207 {
            continue;
        }
        let ms = xml::parse_multistatus(&resp.body)?;
        for item in &ms.items {
            let Some(raw) = item.calendar_data.clone() else {
                continue;
            };
            let todos = parse_vtodos(&raw);
            let etag = item.etag.clone();
            for todo in todos {
                let href = href_path(&item.href);
                let raw = raw.clone();
                let etag = etag.clone();
                // Owned values only: db.write's closure must be 'static.
                db.write(move |conn| {
                    repo::todo::upsert_from_server(
                        conn,
                        account_id,
                        calendar_id,
                        &href,
                        etag.as_deref(),
                        &todo,
                        &raw,
                    )
                })
                .await?;
                count += 1;
            }
        }
    }
    Ok(count)
}

const MULTIGET_BATCH: usize = 20;

/// Result of pushing one local task change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Created,
    Updated,
    Deleted,
}

/// Push one pending local task change to its server. New tasks become
/// `<uid>.ics` resources; edits use If-Match, creates If-None-Match: *, and
/// deletes use If-Match — the same conflict-safe verbs as the event sync.
pub async fn push_task(
    t: &dyn Transport,
    calendar_url: &str,
    row: &repo::todo::TaskSyncRow,
) -> Result<PushOutcome> {
    let path = task_href(calendar_url, &row.caldav_href, &row.ical_uid);
    let abs_url = super::discovery::resolve(calendar_url, &path)?;

    if row.deleted {
        if row.caldav_href.is_none() {
            // Never reached a server: nothing to delete remotely.
            return Ok(PushOutcome::Deleted);
        }
        let headers: Vec<(&str, &str)> = row
            .etag
            .as_deref()
            .map(|etag| vec![("If-Match", etag)])
            .unwrap_or_default();
        let resp = t.request("DELETE", &abs_url, None, &headers, None).await?;
        if !resp.ok() && resp.status != 404 {
            return Err(super::err(format!(
                "DELETE {abs_url}: HTTP {}",
                resp.status
            )));
        }
        return Ok(PushOutcome::Deleted);
    }

    let todo = VTodo {
        uid: row.ical_uid.clone(),
        summary: row.task.summary.clone(),
        description: row.task.description.clone(),
        status: Some(row.task.status.clone()),
        priority: row.task.priority.and_then(|p| u8::try_from(p).ok()),
        percent_complete: row.task.percent_complete.and_then(|p| u8::try_from(p).ok()),
        starts_at_ms: row.task.starts_at,
        due_ms: row.task.due_at,
        due_all_day: row.task.due_all_day,
        completed_ms: row.task.completed_at,
        categories: row.task.categories.clone(),
        reminders: row.task.reminders.clone(),
        sequence: row.sequence,
    };
    let body = serialize_vtodo(&todo);
    let headers: Vec<(&str, &str)> = match row.etag.as_deref() {
        Some(etag) => vec![("If-Match", etag)],
        None => vec![("If-None-Match", "*")],
    };
    let created = row.caldav_href.is_none();
    let mut resp: DavResponse = t
        .request("PUT", &abs_url, None, &headers, Some(body.clone()))
        .await?;
    // Synology sometimes omits the ETag on PUT; read it back cheaply.
    if resp.etag.is_none()
        && let Ok(head) = t.request("HEAD", &abs_url, None, &[], None).await
    {
        resp.etag = head.etag;
    }
    if !resp.ok() {
        return Err(super::err(format!("PUT {abs_url}: HTTP {}", resp.status)));
    }
    // The caller persists href/etag and clears dirty.
    if created {
        Ok(PushOutcome::Created)
    } else {
        Ok(PushOutcome::Updated)
    }
}

/// The absolute-path href a task uses on its server: its existing one, or a
/// fresh `<uid>.ics` under the calendar collection.
pub fn task_href(calendar_url: &str, existing: &Option<String>, uid: &str) -> String {
    match existing {
        Some(href) => href.clone(),
        None => match url::Url::parse(calendar_url) {
            Ok(u) => format!("{}{}.ics", u.path(), sanitize_uid(uid)),
            Err(_) => format!(
                "{}/{}.ics",
                calendar_url.trim_end_matches('/'),
                sanitize_uid(uid)
            ),
        },
    }
}

/// Sanitize a UID into a safe resource name (mirrors the event push).
pub fn sanitize_uid(uid: &str) -> String {
    uid.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '@' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Build an HTTPS transport for a generic CalDAV connection, using the
/// account's saved app password. Tasks only sync for generic CalDAV (which
/// is what Synology is), not Google/Graph.
pub async fn generic_transport(
    db: &crate::db::Db,
    credentials: crate::accounts::credentials::CredentialStoreHandle,
    account_id: i64,
    base_url: &str,
    username: &str,
    connection_id: i64,
) -> Result<HttpTransport> {
    let cfg = crate::db::repo::caldav::ConnectionConfig {
        id: connection_id,
        account_id,
        kind: crate::models::CalendarConnectionKind::Generic,
        base_url: base_url.to_string(),
        username: username.to_string(),
        principal_url: None,
        home_set_url: None,
        enabled: true,
        last_error: None,
    };
    let password = super::task::connection_password(db, credentials, &cfg).await?;
    HttpTransport::new(
        Owner::Account(account_id),
        DavAuth::Basic(username.to_string(), password),
        base_url,
    )
}

/// A task as the UI sees it, with editability filled from calendar rights.
pub fn with_editable(mut task: CalendarTask, editable: bool) -> CalendarTask {
    task.editable = editable;
    task
}

/// Current wall clock, re-exported for tests that stamp tasks.
pub fn now() -> i64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caldav::http::DavResponse;
    use std::sync::Mutex;

    // (method, url, headers) recorded for each request.
    type SeenRequest = (String, String, Vec<(String, String)>);

    #[derive(Default)]
    struct RecordingTransport {
        responses: Mutex<Vec<DavResponse>>,
        seen: Mutex<Vec<SeenRequest>>,
    }

    impl RecordingTransport {
        fn new(responses: Vec<DavResponse>) -> Self {
            Self {
                responses: Mutex::new(responses),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Transport for RecordingTransport {
        async fn request(
            &self,
            method: &str,
            url: &str,
            _depth: Option<&str>,
            extra: &[(&str, &str)],
            body: Option<String>,
        ) -> Result<DavResponse> {
            self.seen.lock().unwrap().push((
                method.to_string(),
                url.to_string(),
                extra
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ));
            assert!(body.is_some() || method == "DELETE" || method == "HEAD");
            let mut r = self.responses.lock().unwrap();
            if r.is_empty() {
                Ok(DavResponse {
                    status: 204,
                    ..Default::default()
                })
            } else {
                Ok(r.remove(0))
            }
        }
    }

    fn todo_collection_propfind() -> String {
        "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
         <d:response><d:href>/caldav/me/calendars/tasks/</d:href><d:propstat><d:prop>\
         <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
         <d:displayname>Tasks</d:displayname>\
         <c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set>\
         <d:current-user-privilege-set><d:privilege><d:write/></d:privilege></d:current-user-privilege-set>\
         </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
         </d:multistatus>"
            .into()
    }

    #[test]
    fn discovers_synology_style_vtodo_collection() {
        let body = todo_collection_propfind();
        let ms = xml::parse_multistatus(&body).unwrap();
        assert_eq!(ms.items.len(), 1);
        assert!(supports_vtodo(&ms.items[0]));
        let lists = todo_collections(&body, "https://synology.example/caldav/me/").unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(
            lists[0].url,
            "https://synology.example/caldav/me/calendars/tasks/"
        );
        assert_eq!(lists[0].display_name.as_deref(), Some("Tasks"));
        assert!(!lists[0].read_only);
    }

    #[test]
    fn vtodo_query_uses_vtodo_comp_filter() {
        let body = report_todo_query();
        assert!(body.contains("VTODO"));
        assert!(!body.contains("VEVENT"));
    }

    #[tokio::test]
    async fn push_creates_new_task_with_if_none_match() {
        let transport = RecordingTransport::new(vec![DavResponse {
            status: 201,
            etag: Some("\"e-new\"".into()),
            ..Default::default()
        }]);
        let row = repo::todo::TaskSyncRow {
            task: crate::models::CalendarTask {
                id: 1,
                account_id: 1,
                calendar_id: Some(5),
                uid: "task-1@synology".into(),
                summary: Some("Buy milk".into()),
                description: None,
                status: "NEEDS-ACTION".into(),
                priority: None,
                percent_complete: None,
                starts_at: None,
                due_at: None,
                due_all_day: false,
                completed_at: None,
                categories: vec![],
                reminders: vec![],
                editable: true,
            },
            ical_uid: "task-1@synology".into(),
            caldav_href: None,
            etag: None,
            ical_raw: None,
            sequence: 0,
            dirty: true,
            deleted: false,
        };
        let outcome = push_task(
            &transport,
            "https://synology.example/caldav/me/calendars/tasks/",
            &row,
        )
        .await
        .unwrap();
        assert_eq!(outcome, PushOutcome::Created);
        let seen = transport.seen.lock().unwrap();
        assert_eq!(seen[0].0, "PUT");
        assert!(
            seen[0]
                .2
                .iter()
                .any(|(k, v)| k == "If-None-Match" && v == "*")
        );
    }
}
