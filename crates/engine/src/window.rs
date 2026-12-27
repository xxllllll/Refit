//! Weekly maintenance window evaluation with full cross-midnight support.

use chrono::{DateTime, Datelike, Local, Timelike};
use refit_protocol::MaintenanceWindow;
use tracing::warn;

/// Evaluate whether automatic updates are allowed at `now` given the configured
/// maintenance windows.
///
/// Rules:
/// - An empty slice means "no restriction" and always returns `true`.
/// - Weekday numbering follows `0 = Sunday .. 6 = Saturday`.
/// - For same-day windows (`start < end`): active when `today ∈ days` and
///   `start <= now_min < end`.
/// - For cross-midnight windows (`start > end`, e.g. `23:00` -> `03:00`):
///   active when `(today ∈ days && now_min >= start)` OR
///   `(yesterday ∈ days && now_min < end)`.
/// - Malformed windows (invalid `HH:MM`, empty `days`, `start == end`) are
///   ignored with a warning rather than panicking.
pub fn is_maintenance_window_open(
    windows: &[MaintenanceWindow],
    now: DateTime<Local>,
) -> bool {
    let weekday = now.weekday().num_days_from_sunday() as u8;
    let now_min = (now.hour() * 60 + now.minute()) as u16;
    is_maintenance_window_open_at_parts(windows, weekday, now_min)
}

/// Pure helper evaluating maintenance windows against an explicit `(weekday, minute_of_day)`
/// tuple (`weekday ∈ 0..=6`, `0 = Sunday`; `now_min ∈ 0..1440`).
pub(crate) fn is_maintenance_window_open_at_parts(
    windows: &[MaintenanceWindow],
    today: u8,
    now_min: u16,
) -> bool {
    if windows.is_empty() {
        return true;
    }

    let yesterday = (today + 6) % 7;

    for window in windows {
        if let Err(err) = window.validate() {
            warn!(
                days = ?window.days,
                start = %window.start,
                end = %window.end,
                reason = %err,
                "跳过非法维护窗口配置"
            );
            continue;
        }

        let Ok(start_min) = MaintenanceWindow::parse_hhmm(&window.start) else {
            continue;
        };
        let Ok(end_min) = MaintenanceWindow::parse_hhmm(&window.end) else {
            continue;
        };

        let matched = if start_min < end_min {
            window.days.contains(&today) && now_min >= start_min && now_min < end_min
        } else {
            // Cross-midnight window (`start_min > end_min`)
            (window.days.contains(&today) && now_min >= start_min)
                || (window.days.contains(&yesterday) && now_min < end_min)
        };

        if matched {
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Construct a `DateTime<Local>` for a known calendar date in 2026:
    /// - 2026-12-20 is Sunday (0)
    /// - 2026-12-21 is Monday (1)
    /// - 2026-12-26 is Saturday (6)
    /// - 2026-12-27 is Sunday (0)
    /// - 2026-12-28 is Monday (1)
    fn local_dt(year: i32, month: u32, day: u32, hour: u32, min: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, min, 0)
            .single()
            .expect("valid local datetime")
    }

    #[test]
    fn empty_windows_always_open() {
        let now = local_dt(2026, 12, 27, 14, 30);
        assert!(is_maintenance_window_open(&[], now));
    }

    #[test]
    fn same_day_window_boundaries() {
        let windows = vec![MaintenanceWindow {
            days: vec![1, 3, 5], // Mon, Wed, Fri
            start: "02:00".into(),
            end: "05:00".into(),
        }];

        // Monday 01:59 -> closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 21, 1, 59)
        ));
        // Monday 02:00 -> open (inclusive start)
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 21, 2, 0)
        ));
        // Monday 04:59 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 21, 4, 59)
        ));
        // Monday 05:00 -> closed (exclusive end)
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 21, 5, 0)
        ));
        // Tuesday 03:00 -> closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 22, 3, 0)
        ));
    }

    #[test]
    fn cross_midnight_saturday_into_sunday() {
        // Saturday (6) 23:00 -> 03:00 (covers Sat 23:00..24:00 & Sun 00:00..03:00)
        let windows = vec![MaintenanceWindow {
            days: vec![6],
            start: "23:00".into(),
            end: "03:00".into(),
        }];

        // Saturday 22:59 -> closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 22, 59)
        ));
        // Saturday 23:00 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 23, 0)
        ));
        // Saturday 23:59 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 23, 59)
        ));
        // Sunday 00:00 -> open (yesterday was Saturday!)
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 0, 0)
        ));
        // Sunday 02:59 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 2, 59)
        ));
        // Sunday 03:00 -> closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 3, 0)
        ));
        // Sunday 23:30 -> closed (Sunday itself is not in `days`)
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 23, 30)
        ));
        // Saturday 01:00 -> closed (yesterday was Friday, not Saturday!)
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 1, 0)
        ));
    }

    #[test]
    fn cross_midnight_sunday_into_monday_wraps_weekday() {
        // Sunday (0) 22:30 -> 01:30 (covers Sun 22:30..24:00 & Mon 00:00..01:30)
        let windows = vec![MaintenanceWindow {
            days: vec![0],
            start: "22:30".into(),
            end: "01:30".into(),
        }];

        // Sunday 22:30 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 22, 30)
        ));
        // Monday 00:00 -> open (yesterday = (1 + 6) % 7 = 0 = Sunday)
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 28, 0, 0)
        ));
        // Monday 01:29 -> open
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 28, 1, 29)
        ));
        // Monday 01:30 -> closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 28, 1, 30)
        ));
        // Sunday 01:00 -> closed (yesterday = (0 + 6) % 7 = 6 = Saturday)
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 27, 1, 0)
        ));
    }

    #[test]
    fn multiple_windows_and_invalid_entries() {
        let windows = vec![
            // Invalid: start == end (should be skipped safely)
            MaintenanceWindow {
                days: vec![0, 1, 2, 3, 4, 5, 6],
                start: "04:00".into(),
                end: "04:00".into(),
            },
            // Valid afternoon window on Wednesday
            MaintenanceWindow {
                days: vec![3],
                start: "13:00".into(),
                end: "14:00".into(),
            },
            // Valid cross-midnight window on Friday
            MaintenanceWindow {
                days: vec![5],
                start: "23:30".into(),
                end: "02:00".into(),
            },
        ];

        // Invalid window must NOT match
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 21, 4, 0)
        ));
        // Wednesday 13:30 matches second window
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 23, 13, 30)
        ));
        // Saturday 01:15 matches third window (Friday cross-midnight)
        assert!(is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 1, 15)
        ));
        // Saturday 02:00 closed
        assert!(!is_maintenance_window_open(
            &windows,
            local_dt(2026, 12, 26, 2, 0)
        ));
    }
}
