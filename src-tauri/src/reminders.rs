//! Reminders and scheduled jobs: Nova's own clock, kept in app data (never in the user's notes).
//!
//! A reminder is a nudge at a time; a job is the same record with `job: true`, and when it fires
//! the panel runs its text through the ordinary agent path, with the ordinary confirmations.
//! Repeating entries move on to their next time when they fire; runs missed while the PC slept
//! come back as one catch-up, never a stack. The morning briefing lives here too because it is
//! "what is due today" plus one remembered day.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Weekday};
use serde::{Deserialize, Serialize};

pub const MAX_REMINDERS: usize = 50;
/// Anything tighter than this is nagging, and a repeating job costs a model call each time.
const MIN_REPEAT_MINUTES: u32 = 5;
/// "Snooze" without an id means the newest reminder that fired within this window.
const SNOOZE_WINDOW_SECS: i64 = 30 * 60;
/// The day turns over at 4 am, so a late night still counts as the day before.
const DAY_STARTS_HOUR: i64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Minutes(u32),
}

impl Repeat {
    pub fn label(self) -> String {
        match self {
            Repeat::Daily => "daily".into(),
            Repeat::Weekdays => "weekdays".into(),
            Repeat::Weekly => "weekly".into(),
            Repeat::Monthly => "monthly".into(),
            Repeat::Minutes(m) if m % 1440 == 0 => format!("every {} days", m / 1440),
            Repeat::Minutes(m) if m % 60 == 0 => format!("every {} hours", m / 60),
            Repeat::Minutes(m) => format!("every {m} minutes"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: String,
    pub text: String,
    /// Unix seconds.
    pub due: i64,
    #[serde(default)]
    pub repeat: Option<Repeat>,
    /// Run `text` through the agent when it fires, instead of only showing it.
    #[serde(default)]
    pub job: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fired {
    pub id: String,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub reminders: Vec<Reminder>,
    /// The last few that went off, so "snooze 10 minutes" knows what it means.
    pub fired: Vec<Fired>,
    /// The last day (YYYY-MM-DD) a morning briefing was given.
    pub brief_day: String,
    /// Ids that were removed or fired as one-offs, so sync removes them on the other PC too.
    pub removed: Vec<String>,
    /// The days the morning card and the evening card were shown (see day.rs).
    pub morning_card_day: String,
    pub evening_card_day: String,
}

impl Store {
    fn forget(&mut self, id: &str) {
        self.removed.push(id.to_string());
        let keep = self.removed.len().saturating_sub(200);
        self.removed.drain(..keep);
    }
}

// ponytail: one process-wide lock around load-modify-save; the scheduler and tool calls are the
// only writers and each holds it for one small file write.
static LOCK: Mutex<()> = Mutex::new(());

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("reminders.json")
}

fn load(file: &Path) -> Store {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(file: &Path, store: &Store) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

/// Load, change, save — under the lock, so the scheduler never races a tool call.
pub fn with_store<T>(data_dir: &Path, f: impl FnOnce(&mut Store) -> Result<T, String>) -> Result<T, String> {
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let file = path(data_dir);
    let mut store = load(&file);
    let out = f(&mut store)?;
    save(&file, &store)?;
    Ok(out)
}

pub fn list(data_dir: &Path) -> Vec<Reminder> {
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut all = load(&path(data_dir)).reminders;
    all.sort_by_key(|r| r.due);
    all
}

fn local(secs: i64) -> DateTime<Local> {
    Local.timestamp_opt(secs, 0).single().unwrap_or_else(Local::now)
}

/// A wall-clock time today; on a DST gap, the earliest real instant after it.
fn resolve(naive: NaiveDateTime) -> Option<DateTime<Local>> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&(naive + Duration::hours(1))).earliest())
}

fn parse_clock(text: &str) -> Option<NaiveTime> {
    let text = text.trim().to_ascii_lowercase();
    let (body, pm) = if let Some(body) = text.strip_suffix("pm") {
        (body.trim(), Some(true))
    } else if let Some(body) = text.strip_suffix("am") {
        (body.trim(), Some(false))
    } else {
        (text.as_str(), None)
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None => (body.parse::<u32>().ok()?, 0),
    };
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        Some(_) if h > 12 => return None,
        _ => h,
    };
    NaiveTime::from_hms_opt(h, m, 0)
}

/// When something is due. Reads "in 10m", "in 2 hours", "YYYY-MM-DDTHH:MM", "YYYY-MM-DD"
/// (9 am), "HH:MM" / "8pm" (today, or tomorrow once it passed), "tomorrow [HH:MM]", "tonight".
pub fn parse_due(text: &str, now: DateTime<Local>) -> Result<DateTime<Local>, String> {
    let raw = text.trim().to_ascii_lowercase();
    let bad = || {
        format!("Couldn't read the time \"{}\". Use \"in 10m\", \"in 2 hours\", \"tomorrow 9:00\", \"18:30\" or YYYY-MM-DDTHH:MM.", text.trim())
    };
    if let Some(rest) = raw.strip_prefix("in ") {
        let minutes = parse_span(rest).ok_or_else(bad)?;
        return Ok(now + Duration::minutes(minutes as i64));
    }
    let today = now.date_naive();
    let at = |date: NaiveDate, time: NaiveTime| resolve(date.and_time(time)).ok_or_else(bad);
    if raw == "tonight" {
        let tonight = at(today, NaiveTime::from_hms_opt(20, 0, 0).unwrap())?;
        return if tonight > now { Ok(tonight) } else { at(today + Duration::days(1), tonight.time()) };
    }
    if let Some(rest) = raw.strip_prefix("tomorrow") {
        let rest = rest.trim().trim_start_matches("at").trim();
        let time = if rest.is_empty() { NaiveTime::from_hms_opt(9, 0, 0).unwrap() } else { parse_clock(rest).ok_or_else(bad)? };
        return at(today + Duration::days(1), time);
    }
    // `raw` is lowercased, so the ISO "T" arrives as "t".
    let spaced = raw.replacen('t', " ", 1);
    for format in ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&spaced, format) {
            return resolve(naive).ok_or_else(bad);
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(&raw, "%Y-%m-%d") {
        return at(date, NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    }
    let clock = parse_clock(raw.trim_start_matches("at").trim()).ok_or_else(bad)?;
    let today_at = at(today, clock)?;
    if today_at > now { Ok(today_at) } else { at(today + Duration::days(1), clock) }
}

/// "10m", "10 minutes", "2h", "1.5 hours", "3 days" → minutes.
fn parse_span(text: &str) -> Option<u32> {
    let text = text.trim();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let amount: f64 = text[..split].parse().ok()?;
    let unit = text[split..].trim().trim_end_matches('s');
    let per = match unit {
        "m" | "min" | "minute" => 1.0,
        "h" | "hr" | "hour" => 60.0,
        "d" | "day" => 1440.0,
        "w" | "wk" | "week" => 10080.0,
        _ => return None,
    };
    let minutes = (amount * per).round();
    (1.0..=525_600.0).contains(&minutes).then_some(minutes as u32)
}

/// "daily", "weekdays", "weekly", "monthly", "every 2 hours" (5 minutes or more). Blank or
/// "none" is no repeat.
pub fn parse_repeat(text: &str) -> Result<Option<Repeat>, String> {
    let raw = text.trim().to_ascii_lowercase();
    Ok(Some(match raw.as_str() {
        "" | "none" | "once" | "no" => return Ok(None),
        "daily" | "every day" => Repeat::Daily,
        "weekdays" | "every weekday" => Repeat::Weekdays,
        "weekly" | "every week" => Repeat::Weekly,
        "monthly" | "every month" => Repeat::Monthly,
        "hourly" | "every hour" => Repeat::Minutes(60),
        other => {
            let minutes = other.strip_prefix("every ").and_then(parse_span).ok_or_else(|| {
                format!("Couldn't read the repeat \"{}\". Use daily, weekdays, weekly, monthly or \"every 2 hours\".", text.trim())
            })?;
            if minutes < MIN_REPEAT_MINUTES {
                return Err(format!("Repeat every {MIN_REPEAT_MINUTES} minutes or more."));
            }
            Repeat::Minutes(minutes)
        }
    }))
}

fn step(repeat: Repeat, from: DateTime<Local>) -> DateTime<Local> {
    let wall = from.naive_local();
    let next = match repeat {
        Repeat::Minutes(m) => return from + Duration::minutes(m as i64),
        Repeat::Daily => wall + Duration::days(1),
        Repeat::Weekly => wall + Duration::weeks(1),
        Repeat::Monthly => wall
            .checked_add_months(chrono::Months::new(1))
            .unwrap_or(wall + Duration::days(30)),
        Repeat::Weekdays => {
            let mut day = wall + Duration::days(1);
            while matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
                day += Duration::days(1);
            }
            day
        }
    };
    resolve(next).unwrap_or(from + Duration::days(1))
}

/// The first time a series starting at `due` lands after `now`.
pub fn next_after(repeat: Repeat, due: DateTime<Local>, now: DateTime<Local>) -> DateTime<Local> {
    let mut next = due;
    // A long sleep on a minutes repeat: jump close to now instead of stepping thousands of times.
    if let Repeat::Minutes(m) = repeat {
        let behind = (now - next).num_minutes();
        if behind > 0 {
            next += Duration::minutes(behind / m as i64 * m as i64);
        }
    }
    while next <= now {
        next = step(repeat, next);
    }
    next
}

/// "Weekdays at 8" set on a Saturday starts Monday.
fn first_on(repeat: Option<Repeat>, due: DateTime<Local>) -> DateTime<Local> {
    match repeat {
        Some(Repeat::Weekdays) if matches!(due.weekday(), Weekday::Sat | Weekday::Sun) => step(Repeat::Weekdays, due),
        _ => due,
    }
}

fn new_id(store: &Store, now: i64) -> String {
    let mut seed = (now as u64).wrapping_mul(2_654_435_761) ^ store.reminders.len() as u64;
    loop {
        let id = format!("r{:06x}", seed & 0xff_ffff);
        if !store.reminders.iter().any(|r| r.id == id) {
            return id;
        }
        seed = seed.wrapping_add(0x9e37_79b9);
    }
}

pub fn add(data_dir: &Path, text: &str, due: &str, repeat: &str, job: bool) -> Result<Reminder, String> {
    let now = Local::now();
    let text = text.trim();
    if text.is_empty() {
        return Err("A reminder needs some text.".into());
    }
    if text.chars().count() > 2000 {
        return Err("Keep a reminder under 2,000 characters.".into());
    }
    let repeat = parse_repeat(repeat)?;
    let due = first_on(repeat, parse_due(due, now)?);
    with_store(data_dir, |store| {
        if store.reminders.len() >= MAX_REMINDERS {
            return Err(format!("There are already {MAX_REMINDERS} reminders. Remove one first."));
        }
        let reminder = Reminder { id: new_id(store, now.timestamp()), text: text.to_string(), due: due.timestamp(), repeat, job };
        store.reminders.push(reminder.clone());
        Ok(reminder)
    })
}

pub fn remove(data_dir: &Path, id: &str) -> Result<Reminder, String> {
    with_store(data_dir, |store| {
        let index = store.reminders.iter().position(|r| r.id == id.trim())
            .ok_or_else(|| format!("There is no reminder {id}."))?;
        let removed = store.reminders.remove(index);
        store.forget(&removed.id);
        Ok(removed)
    })
}

/// Brings a reminder back later: the given id, or the newest one that fired in the last half hour.
/// It always comes back as a one-off; a repeating series keeps its own schedule.
pub fn snooze(data_dir: &Path, id: &str, until: &str) -> Result<Reminder, String> {
    let now = Local::now();
    let rel = until.trim();
    let rel = if rel.chars().next().is_some_and(|c| c.is_ascii_digit()) && parse_clock(rel).is_none() {
        format!("in {rel}")
    } else {
        rel.to_string()
    };
    let due = parse_due(if rel.is_empty() { "in 10m" } else { &rel }, now)?;
    with_store(data_dir, |store| {
        let id = id.trim();
        let text = if !id.is_empty() {
            store.reminders.iter().find(|r| r.id == id).map(|r| r.text.clone())
                .or_else(|| store.fired.iter().find(|f| f.id == id).map(|f| f.text.clone()))
        } else {
            store.fired.iter()
                .filter(|f| now.timestamp() - f.at <= SNOOZE_WINDOW_SECS)
                .max_by_key(|f| f.at)
                .map(|f| f.text.clone())
        }
        .ok_or("Nothing went off recently to snooze.")?;
        // Snoozing a one-off that is still pending moves it rather than duplicating it.
        if store.reminders.iter().any(|r| r.id == id && r.repeat.is_none()) {
            store.reminders.retain(|r| r.id != id);
            store.forget(id);
        }
        let reminder = Reminder { id: new_id(store, now.timestamp()), text, due: due.timestamp(), repeat: None, job: false };
        store.reminders.push(reminder.clone());
        Ok(reminder)
    })
}

/// The reminders whose time has come. Repeating ones move on; one-offs are removed.
pub fn take_due(data_dir: &Path, now: DateTime<Local>) -> Vec<Reminder> {
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let file = path(data_dir);
    let mut store = load(&file);
    let due = take_due_in(&mut store, now);
    if !due.is_empty() {
        let _ = save(&file, &store);
    }
    due
}

fn take_due_in(store: &mut Store, now: DateTime<Local>) -> Vec<Reminder> {
    let stamp = now.timestamp();
    let fired: Vec<Reminder> = store.reminders.iter().filter(|r| r.due <= stamp).cloned().collect();
    if fired.is_empty() {
        return fired;
    }
    store.reminders.retain_mut(|r| {
        if r.due > stamp {
            return true;
        }
        match r.repeat {
            Some(repeat) => {
                r.due = next_after(repeat, local(r.due), now).timestamp();
                true
            }
            None => false,
        }
    });
    for one_off in fired.iter().filter(|r| r.repeat.is_none()) {
        store.forget(&one_off.id);
    }
    store.fired.extend(fired.iter().map(|r| Fired { id: r.id.clone(), text: r.text.clone(), at: stamp }));
    let keep = store.fired.len().saturating_sub(10);
    store.fired.drain(..keep);
    fired
}

pub fn when(secs: i64) -> String {
    let at = local(secs);
    let today = Local::now().date_naive();
    let day = if at.date_naive() == today {
        "today".to_string()
    } else if at.date_naive() == today + Duration::days(1) {
        "tomorrow".to_string()
    } else {
        at.format("%a %Y-%m-%d").to_string()
    };
    format!("{day} {:02}:{:02}", at.hour(), at.minute())
}

/// One line per reminder, for the agent.
pub fn text(list: &[Reminder]) -> String {
    if list.is_empty() {
        return "No reminders or scheduled jobs.".into();
    }
    list.iter()
        .map(|r| {
            format!(
                "- {}: {}{} — {}{}",
                r.id,
                if r.job { "[job] " } else { "" },
                r.text.chars().take(120).collect::<String>(),
                when(r.due),
                r.repeat.map(|repeat| format!(" (repeats {})", repeat.label())).unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn brief_day(now: DateTime<Local>) -> String {
    (now - Duration::hours(DAY_STARTS_HOUR)).format("%Y-%m-%d").to_string()
}

/// The morning-briefing note for the first conversation of the day, or `None` once it was given.
/// Calling it marks the day as briefed.
pub fn briefing(data_dir: &Path, now: DateTime<Local>) -> Option<String> {
    with_store(data_dir, |store| Ok(briefing_in(store, now))).ok().flatten()
}

fn briefing_in(store: &mut Store, now: DateTime<Local>) -> Option<String> {
    let day = brief_day(now);
    if store.brief_day == day {
        return None;
    }
    store.brief_day = day;
    let end_of_day = resolve((now - Duration::hours(DAY_STARTS_HOUR)).date_naive().succ_opt()?.and_hms_opt(DAY_STARTS_HOUR as u32, 0, 0)?)?;
    let mut today: Vec<&Reminder> = store.reminders.iter().filter(|r| r.due <= end_of_day.timestamp()).collect();
    today.sort_by_key(|r| r.due);
    let list = if today.is_empty() {
        "No reminders are due today.".to_string()
    } else {
        today.iter().map(|r| format!("- {} at {}", r.text.chars().take(120).collect::<String>(), when(r.due))).collect::<Vec<_>>().join("\n")
    };
    Some(format!(
        "\n\nMorning briefing: this is the user's first conversation today. Start your reply with a short greeting that fits the time of day, then what is due today or overdue from these reminders and any open commitments above, soonest first, in at most four short sentences. If nothing is due, just greet briefly. Then answer the request.\nToday's reminders:\n{list}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        resolve(NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()).unwrap()
    }

    #[test]
    fn due_times_read_the_common_shapes() {
        let now = at(2026, 11, 28, 10, 0); // a Saturday
        assert_eq!(parse_due("in 10m", now).unwrap(), now + Duration::minutes(10));
        assert_eq!(parse_due("in 1.5 hours", now).unwrap(), now + Duration::minutes(90));
        assert_eq!(parse_due("tomorrow", now).unwrap(), at(2026, 11, 29, 9, 0));
        assert_eq!(parse_due("tomorrow at 7:30", now).unwrap(), at(2026, 11, 29, 7, 30));
        assert_eq!(parse_due("18:30", now).unwrap(), at(2026, 11, 28, 18, 30));
        assert_eq!(parse_due("9am", now).unwrap(), at(2026, 11, 29, 9, 0));
        assert_eq!(parse_due("8pm", now).unwrap(), at(2026, 11, 28, 20, 0));
        assert_eq!(parse_due("2026-12-01T08:15", now).unwrap(), at(2026, 12, 1, 8, 15));
        assert_eq!(parse_due("tonight", now).unwrap(), at(2026, 11, 28, 20, 0));
        assert!(parse_due("whenever", now).is_err());
    }

    #[test]
    fn repeats_parse_and_step() {
        assert_eq!(parse_repeat("").unwrap(), None);
        assert_eq!(parse_repeat("every 2 hours").unwrap(), Some(Repeat::Minutes(120)));
        assert!(parse_repeat("every 1 minute").is_err());
        let friday = at(2026, 11, 27, 8, 0);
        assert_eq!(step(Repeat::Weekdays, friday), at(2026, 11, 30, 8, 0));
        assert_eq!(step(Repeat::Monthly, at(2026, 1, 31, 8, 0)), at(2026, 2, 28, 8, 0));
        // Missed runs collapse to one catch-up: the next time is after now, not the one after due.
        let next = next_after(Repeat::Daily, at(2026, 11, 20, 8, 0), at(2026, 11, 28, 10, 0));
        assert_eq!(next, at(2026, 11, 29, 8, 0));
        assert_eq!(first_on(Some(Repeat::Weekdays), at(2026, 11, 28, 8, 0)), at(2026, 11, 30, 8, 0));
    }

    #[test]
    fn firing_moves_repeats_drops_one_offs_and_briefs_once_a_day() {
        let now = at(2026, 11, 28, 10, 0);
        let mut store = Store {
            reminders: vec![
                Reminder { id: "a".into(), text: "stretch".into(), due: (now - Duration::minutes(1)).timestamp(), repeat: Some(Repeat::Daily), job: false },
                Reminder { id: "b".into(), text: "call mum".into(), due: (now - Duration::minutes(1)).timestamp(), repeat: None, job: false },
                Reminder { id: "c".into(), text: "later".into(), due: (now + Duration::hours(3)).timestamp(), repeat: None, job: false },
            ],
            ..Store::default()
        };
        let fired = take_due_in(&mut store, now);
        assert_eq!(fired.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(store.reminders.len(), 2);
        assert!(store.reminders.iter().all(|r| r.due > now.timestamp()));
        assert_eq!(store.fired.len(), 2);

        let note = briefing_in(&mut store, now).expect("first conversation of the day");
        assert!(note.contains("later"));
        assert!(!note.contains("stretch"), "tomorrow's repeat is not due today");
        assert!(briefing_in(&mut store, now + Duration::hours(2)).is_none());
        // 2 am the next calendar day still belongs to today.
        assert!(briefing_in(&mut store, at(2026, 11, 29, 2, 0)).is_none());
        assert!(briefing_in(&mut store, at(2026, 11, 29, 5, 0)).is_some());
    }
}
