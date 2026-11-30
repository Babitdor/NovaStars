//! A shape to the day: a morning card the first time the user is at the PC (today's reminders
//! and the next step of the active task), and an evening "here's what you finished". Plain
//! templates, no model call. No guilt metrics: an evening with nothing finished says nothing.

use chrono::{DateTime, Duration, Local, Timelike};
use serde::Serialize;

use crate::reminders::{self, Reminder};
use crate::tasks::TaskBoard;

/// The day turns over at 4 am, like the morning briefing.
const DAY_STARTS_HOUR: i64 = 4;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DayCard {
    /// "morning" or "evening".
    pub kind: &'static str,
    pub title: String,
    pub text: String,
}

pub fn day_key(now: DateTime<Local>) -> String {
    (now - Duration::hours(DAY_STARTS_HOUR)).format("%Y-%m-%d").to_string()
}

fn day_start(now: DateTime<Local>) -> i64 {
    let key_date = (now - Duration::hours(DAY_STARTS_HOUR)).date_naive();
    key_date.and_hms_opt(DAY_STARTS_HOUR as u32, 0, 0)
        .and_then(|naive| naive.and_local_timezone(Local).earliest())
        .map_or(now.timestamp() - 86_400, |start| start.timestamp())
}

pub fn morning(name: &str, today: &[Reminder], board: &TaskBoard, now: DateTime<Local>) -> DayCard {
    let greeting = match now.hour() {
        4..=11 => "Good morning",
        12..=16 => "Good afternoon",
        _ => "Good evening",
    };
    let mut text = if name.trim().is_empty() { format!("{greeting}.") } else { format!("{greeting}, {}.", name.trim()) };
    match today.len() {
        0 => {}
        1 => text.push_str(&format!(" One reminder today: {} at {}.", today[0].text, reminders::when(today[0].due).trim_start_matches("today "))),
        n => text.push_str(&format!(" {n} reminders today, first {} at {}.", today[0].text, reminders::when(today[0].due).trim_start_matches("today "))),
    }
    if let Some(task) = board.active.and_then(|id| board.tasks.iter().find(|t| t.id == id)) {
        if let Some(step) = task.current() {
            text.push_str(&format!(" Next on \"{}\": {}.", task.goal, step.text.trim_end_matches('.')));
        }
    }
    if today.is_empty() && board.active.is_none() {
        text.push_str(" Nothing scheduled. Want to plan the day?");
    }
    DayCard { kind: "morning", title: "Today".into(), text }
}

/// `None` when nothing was finished today: the evening never counts what didn't happen.
pub fn evening(name: &str, board: &TaskBoard, now: DateTime<Local>) -> Option<DayCard> {
    let since = day_start(now);
    let done: Vec<(String, usize)> = board.tasks.iter()
        .map(|task| (task.goal.clone(), task.done_since(since)))
        .filter(|(_, count)| *count > 0)
        .collect();
    let total: usize = done.iter().map(|(_, count)| count).sum();
    if total == 0 {
        return None;
    }
    let parts: Vec<String> = done.iter().take(3).map(|(goal, count)| {
        if *count == 1 { format!("a step on \"{goal}\"") } else { format!("{count} steps on \"{goal}\"") }
    }).collect();
    let list = match parts.len() {
        1 => parts[0].clone(),
        2 => format!("{} and {}", parts[0], parts[1]),
        _ => format!("{}, {} and {}", parts[0], parts[1], parts[2]),
    };
    let who = if name.trim().is_empty() { String::new() } else { format!(", {}", name.trim()) };
    Some(DayCard { kind: "evening", title: "Today".into(), text: format!("Here's what you finished today{who}: {list}. That's real progress.") })
}

/// One look per scheduler tick: a card when it's time and the user is actually at the PC.
#[cfg(windows)]
pub fn tick(app: &tauri::AppHandle, data: &std::path::Path) -> Option<DayCard> {
    let settings = crate::current_settings(app);
    if !(settings.morning_briefing || settings.evening_recap) || idle_seconds() > 90 {
        return None;
    }
    let now = Local::now();
    let key = day_key(now);
    let board = crate::board(app);
    reminders::with_store(data, |store| {
        if settings.morning_briefing && store.morning_card_day != key {
            store.morning_card_day = key.clone();
            let end = day_start(now) + 86_400;
            let mut today: Vec<Reminder> = store.reminders.iter().filter(|r| r.due <= end).cloned().collect();
            today.sort_by_key(|r| r.due);
            return Ok(Some(morning(&settings.user_name, &today, &board, now)));
        }
        if settings.evening_recap && store.evening_card_day != key && now.hour() as u8 >= settings.recap_hour.min(23) {
            store.evening_card_day = key.clone();
            return Ok(evening(&settings.user_name, &board, now));
        }
        Ok(None)
    })
    .ok()
    .flatten()
}

/// Seconds since the last keyboard or mouse input anywhere on the PC.
#[cfg(windows)]
pub(crate) fn idle_seconds() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return 0;
    }
    (unsafe { GetTickCount() }.wrapping_sub(info.dwTime) / 1000) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::TaskState;
    use chrono::TimeZone;

    /// Today at `h`: reminder times are worded relative to today.
    fn at(h: u32) -> DateTime<Local> {
        let today = Local::now().date_naive();
        Local.from_local_datetime(&today.and_hms_opt(h, 0, 0).unwrap()).earliest().unwrap()
    }

    #[test]
    fn the_morning_card_names_the_day_and_the_next_step() {
        let mut board = TaskBoard::default();
        board.add(TaskState::from_texts("write the report", vec!["outline it".into()])).unwrap();
        let reminder = Reminder { id: "r1".into(), text: "call the bank".into(), due: at(9).timestamp() + 1800, repeat: None, job: false };
        let card = morning("Babitdor", &[reminder], &board, at(8));
        assert_eq!(card.text, "Good morning, Babitdor. One reminder today: call the bank at 09:30. Next on \"write the report\": outline it.");
        let empty = morning("", &[], &TaskBoard::default(), at(14));
        assert_eq!(empty.text, "Good afternoon. Nothing scheduled. Want to plan the day?");
    }

    #[test]
    fn the_evening_counts_only_what_was_finished_and_is_silent_otherwise() {
        let mut board = TaskBoard::default();
        board.add(TaskState::from_texts("clean the kitchen", vec!["a".into(), "b".into(), "c".into()])).unwrap();
        assert!(evening("", &board, Local::now()).is_none(), "nothing done: no card, no guilt");
        let task = board.active_mut().unwrap();
        task.complete_current();
        task.complete_current();
        let card = evening("Ada", &board, Local::now()).unwrap();
        assert_eq!(card.text, "Here's what you finished today, Ada: 2 steps on \"clean the kitchen\". That's real progress.");
    }
}
