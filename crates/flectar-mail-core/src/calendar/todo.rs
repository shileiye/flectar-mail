//! iCalendar VTODO (RFC 5545 §3.6.2) codec for CalDAV task lists.
//!
//! Kept self-contained from [`super::mod`]'s VEVENT parser on purpose: the
//! calendar module is one of the files upstream changes most, and a task
//! feature layered on top of it would produce a merge conflict on every
//! upstream sync. This file only depends on the small, stable date helper
//! [`super::parse_dt`] and on its own line unfolding, so a future
//! `git merge upstream/main` lands cleanly here.
//!
//! Synology Calendar serves tasks as ordinary VTODO resources inside a
//! calendar collection whose `supported-calendar-component-set` contains
//! `VTODO`. Nothing in the wire format is Synology-specific; the collection
//! detection lives in [`crate::caldav::todo`].

use std::borrow::Cow;

use chrono::{TimeZone, Utc};

use super::parse_dt;

/// A task parsed from one VTODO component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VTodo {
    pub uid: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    /// RFC 5545 STATUS: NEEDS-ACTION | COMPLETED | IN-PROCESS | CANCELLED.
    pub status: Option<String>,
    /// RFC 5545 PRIORITY: 0 (undefined) .. 9 (lowest).
    pub priority: Option<u8>,
    /// DUE as epoch milliseconds; `all_day` marks a DATE value.
    pub due_ms: Option<i64>,
    pub due_all_day: bool,
    /// COMPLETED as epoch milliseconds.
    pub completed_ms: Option<i64>,
    /// DTSTART as epoch milliseconds, when a task has one.
    pub starts_at_ms: Option<i64>,
    pub sequence: i64,
    /// Percent complete (0-100) from the PERCENT-COMPLETE property.
    pub percent_complete: Option<u8>,
    /// The VEVENT/TODO's categories, kept so edits round-trip on Synology.
    pub categories: Vec<String>,
    /// VALARM trigger offsets in minutes before DUE (RFC 5545 negative
    /// TRIGGER durations), one per reminder.
    pub reminders: Vec<i64>,
}

fn unfold(text: &str) -> Vec<Cow<'_, str>> {
    let mut out: Vec<Cow<'_, str>> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some((indent, rest)) = line.split_once(' ')
            && indent.is_empty()
            && out
                .last()
                .is_some_and(|prev| !prev.is_empty() && !prev.starts_with([' ', '\t']))
        {
            let mut owned = out.pop().unwrap().into_owned();
            owned.push_str(rest);
            out.push(Cow::Owned(owned));
            continue;
        }
        if line.starts_with([' ', '\t'])
            && let Some(prev) = out.last_mut()
        {
            let mut owned = prev.clone().into_owned();
            owned.push_str(line.trim_start_matches([' ', '\t']));
            *prev = Cow::Owned(owned);
            continue;
        }
        out.push(Cow::Borrowed(line));
    }
    out
}

/// One parsed iCalendar content line: key, parameters, value.
type Property<'a> = (&'a str, Vec<(String, String)>, &'a str);

fn split_prop(line: &str) -> Option<Property<'_>> {
    let (left, value) = line.split_once(':')?;
    let mut segments = left.split(';');
    let key = segments.next()?;
    let mut params = Vec::new();
    for segment in segments {
        if let Some((name, v)) = segment.split_once('=') {
            params.push((name.to_ascii_uppercase(), v.to_string()));
        }
    }
    Some((key, params, value))
}

fn unescape(value: &str) -> String {
    value
        .replace("\\n", "\n")
        .replace("\\N", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

/// Escape one text value per RFC 5545 §3.3.11.
fn escape_text(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

/// Parse an iCalendar DURATION (e.g. `-PT15M`, `-P1D`, `PT30M`) into signed
/// minutes. Only the parts that matter for VALARM triggers are handled.
fn parse_alarm_minutes(value: &str) -> Option<i64> {
    let v = value.trim();
    let (sign, v) = if let Some(rest) = v.strip_prefix('-') {
        (-1i64, rest)
    } else if let Some(rest) = v.strip_prefix('+') {
        (1i64, rest)
    } else {
        (1i64, v)
    };
    let v = v.strip_prefix('P')?;
    if v.is_empty() {
        return None;
    }
    let (time_part, date_part) = v.split_once('T').map_or(("", v), |(d, t)| (t, d));
    let mut minutes = 0i64;
    let mut number = String::new();
    for ch in date_part.chars().chain(time_part.chars()) {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        let n: i64 = number.parse().unwrap_or(0);
        number.clear();
        minutes += match ch {
            'D' => n * 1440,
            'H' => n * 60,
            'M' => n,
            'S' => n / 60,
            _ => 0,
        };
    }
    // TRIGGER is stored as minutes before DUE, so a -PT15M becomes +15.
    let before = sign * minutes;
    Some(if before >= 0 { before } else { -before })
}

/// Parse every VTODO in `text`, collecting VALARM TRIGGERs as reminders.
pub fn parse_vtodos(text: &str) -> Vec<VTodo> {
    let lines = unfold(text);
    let mut out = Vec::new();
    let mut current: Option<VTodo> = None;
    let mut nested = 0usize;
    let mut in_alarm = false;
    let mut alarm_minutes: Option<i64> = None;
    for line in &lines {
        let Some((key, _params, value)) = split_prop(line) else {
            continue;
        };
        match key {
            "BEGIN" if value.eq_ignore_ascii_case("VTODO") && current.is_none() => {
                current = Some(VTodo::default());
                nested = 0;
                in_alarm = false;
                alarm_minutes = None;
            }
            "BEGIN" if value.eq_ignore_ascii_case("VALARM") && current.is_some() => {
                nested += 1;
                in_alarm = true;
                alarm_minutes = None;
            }
            "BEGIN" if current.is_some() => nested += 1,
            "END" if value.eq_ignore_ascii_case("VALARM") && current.is_some() => {
                if let (Some(todo), Some(mins)) = (current.as_mut(), alarm_minutes.take()) {
                    if !todo.reminders.contains(&mins) {
                        todo.reminders.push(mins);
                    }
                }
                in_alarm = false;
                nested = nested.saturating_sub(1);
            }
            "END" if current.is_some() && nested > 0 => nested -= 1,
            "END" if value.eq_ignore_ascii_case("VTODO") => {
                if let Some(todo) = current.take()
                    && !todo.uid.is_empty()
                {
                    out.push(todo);
                }
            }
            "TRIGGER" if in_alarm => {
                alarm_minutes = parse_alarm_minutes(value);
            }
            _ if nested > 0 => {}
            _ => {
                let Some(todo) = current.as_mut() else {
                    continue;
                };
                match key {
                    "UID" => todo.uid = value.trim().to_string(),
                    "SUMMARY" => todo.summary = Some(unescape(value.trim())),
                    "DESCRIPTION" => todo.description = Some(unescape(value.trim())),
                    "STATUS" => todo.status = Some(value.trim().to_ascii_uppercase()),
                    "PRIORITY" => todo.priority = value.trim().parse().ok(),
                    "PERCENT-COMPLETE" => todo.percent_complete = value.trim().parse().ok(),
                    "SEQUENCE" => todo.sequence = value.trim().parse().unwrap_or(0),
                    "DUE" => {
                        if let Some((ms, all_day)) = parse_dt(value) {
                            todo.due_ms = Some(ms);
                            todo.due_all_day = all_day;
                        }
                    }
                    "COMPLETED" => todo.completed_ms = parse_dt(value).map(|(ms, _)| ms),
                    "DTSTART" => todo.starts_at_ms = parse_dt(value).map(|(ms, _)| ms),
                    "CATEGORIES" => {
                        for category in value.split(',') {
                            let category = unescape(category.trim());
                            if !category.is_empty() {
                                todo.categories.push(category);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// Format a task as epoch milliseconds in UTC iCalendar form (`...Z`).
fn format_utc(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| Utc.timestamp_millis_opt(0).unwrap())
        .format("%Y%m%dT%H%M%SZ")
        .to_string()
}

/// Format a day-only value as a civil DATE (`YYYYMMDD`).
fn format_day(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| Utc.timestamp_millis_opt(0).unwrap())
        .format("%Y%m%d")
        .to_string()
}

/// Serialize one task as a complete VCALENDAR with a single VTODO. The CRLF
/// line endings, VERSION and PRODID are what Synology Calendar expects for
/// PUT.
pub fn serialize_vtodo(todo: &VTodo) -> String {
    let mut out = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Flectar Mail//Task//EN\r\nBEGIN:VTODO\r\n",
    );
    out.push_str("DTSTAMP:");
    out.push_str(&format_utc(now_ms()));
    out.push_str("\r\nUID:");
    out.push_str(&todo.uid);
    out.push_str("\r\nSEQUENCE:");
    out.push_str(&todo.sequence.to_string());
    if let Some(summary) = &todo.summary {
        out.push_str("\r\nSUMMARY:");
        out.push_str(&escape_text(summary));
    }
    if let Some(description) = &todo.description {
        out.push_str("\r\nDESCRIPTION:");
        out.push_str(&escape_text(description));
    }
    if let Some(status) = &todo.status {
        out.push_str("\r\nSTATUS:");
        out.push_str(status);
    }
    if let Some(priority) = todo.priority {
        out.push_str("\r\nPRIORITY:");
        out.push_str(&priority.to_string());
    }
    if let Some(percent) = todo.percent_complete {
        out.push_str("\r\nPERCENT-COMPLETE:");
        out.push_str(&percent.to_string());
    }
    if let Some(starts) = todo.starts_at_ms {
        out.push_str("\r\nDTSTART:");
        out.push_str(&format_utc(starts));
    }
    if let Some(due) = todo.due_ms {
        let due_value = if todo.due_all_day {
            format_day(due)
        } else {
            format_utc(due)
        };
        out.push_str("\r\nDUE:");
        out.push_str(&due_value);
    }
    if let Some(completed) = todo.completed_ms {
        out.push_str("\r\nCOMPLETED:");
        out.push_str(&format_utc(completed));
    }
    if !todo.categories.is_empty() {
        out.push_str("\r\nCATEGORIES:");
        out.push_str(
            &todo
                .categories
                .iter()
                .map(|c| escape_text(c))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    for minutes in &todo.reminders {
        let minutes = (*minutes).clamp(0, 60 * 24 * 365);
        out.push_str("\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Task reminder\r\n");
        out.push_str(&format!("TRIGGER:-PT{}M\r\nEND:VALARM", minutes));
    }
    out.push_str("\r\nEND:VTODO\r\nEND:VCALENDAR\r\n");
    out
}

/// Convenience: a new task with a generated UID and NEEDS-ACTION status.
pub fn new_todo() -> VTodo {
    VTodo {
        uid: crate::carddav::vcard::new_uid(),
        status: Some("NEEDS-ACTION".into()),
        sequence: 0,
        ..VTodo::default()
    }
}

fn now_ms() -> i64 {
    crate::models::now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synology_style_vtodo() {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\n\
UID:task-1@synology\r\nSUMMARY:Buy milk\\, please\r\nDESCRIPTION:line1\\nline2\r\n\
STATUS:NEEDS-ACTION\r\nPRIORITY:1\r\nDUE;VALUE=DATE:20261220\r\nCATEGORIES:Home,Errands\r\n\
END:VTODO\r\nEND:VCALENDAR\r\n";
        let todos = parse_vtodos(ics);
        assert_eq!(todos.len(), 1);
        let t = &todos[0];
        assert_eq!(t.uid, "task-1@synology");
        assert_eq!(t.summary.as_deref(), Some("Buy milk, please"));
        assert_eq!(t.description.as_deref(), Some("line1\nline2"));
        assert_eq!(t.status.as_deref(), Some("NEEDS-ACTION"));
        assert_eq!(t.priority, Some(1));
        assert!(t.due_all_day);
        assert_eq!(t.categories, vec!["Home", "Errands"]);
    }

    #[test]
    fn ignores_valarm_and_nested_components() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:a\r\nSUMMARY:A\r\n\
BEGIN:VALARM\r\nSUMMARY:not the task\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR";
        let todos = parse_vtodos(ics);
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].summary.as_deref(), Some("A"));
    }

    #[test]
    fn round_trips_a_completed_task() {
        let mut t = VTodo {
            uid: "done@x".into(),
            summary: Some("Finish report".into()),
            status: Some("COMPLETED".into()),
            completed_ms: Some(1_700_000_000_000),
            ..VTodo::default()
        };
        t.sequence = 2;
        let ics = serialize_vtodo(&t);
        assert!(ics.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0"));
        assert!(ics.contains("BEGIN:VTODO\r\n"));
        assert!(ics.contains("STATUS:COMPLETED"));
        assert!(ics.contains("SEQUENCE:2"));
        let parsed = parse_vtodos(&ics);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].uid, "done@x");
        assert_eq!(parsed[0].status.as_deref(), Some("COMPLETED"));
        assert_eq!(parsed[0].completed_ms, Some(1_700_000_000_000));
    }

    #[test]
    fn valarm_reminders_round_trip() {
        let mut t = VTodo {
            uid: "rem@x".into(),
            summary: Some("With reminders".into()),
            reminders: vec![15, 60],
            ..VTodo::default()
        };
        t.due_ms = Some(1_700_000_000_000);
        let ics = serialize_vtodo(&t);
        assert!(ics.contains("TRIGGER:-PT15M"));
        assert!(ics.contains("TRIGGER:-PT60M"));
        let parsed = parse_vtodos(&ics);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].reminders, vec![15, 60]);
    }

    #[test]
    fn parses_synology_style_valarm() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:a\r\nSUMMARY:A\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;RELATED=START:-PT10M\r\nEND:VALARM\r\n\
END:VTODO\r\nEND:VCALENDAR\r\n";
        let todos = parse_vtodos(ics);
        assert_eq!(todos[0].reminders, vec![10]);
    }

    #[test]
    fn escapes_text_values() {
        let t = VTodo {
            uid: "esc@x".into(),
            summary: Some("a,b;c\nd".into()),
            ..VTodo::default()
        };
        let ics = serialize_vtodo(&t);
        assert!(ics.contains("SUMMARY:a\\,b\\;c\\nd"));
        let parsed = parse_vtodos(&ics);
        assert_eq!(parsed[0].summary.as_deref(), Some("a,b;c\nd"));
    }
}
