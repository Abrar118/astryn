//! Report windows for the assistant `get_report` tool: a Rust port of
//! `src/lib/reportWindow.ts`. Dhaka is UTC+6 year-round (no DST).

use time::{Date, Duration, OffsetDateTime, Time, UtcOffset};

use crate::generators::facts::{ReportKind, WindowArgs};

fn dhaka() -> UtcOffset {
    UtcOffset::from_hms(6, 0, 0).expect("valid offset")
}

fn ymd(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month() as u8, d.day())
}

/// Midnight of a Dhaka calendar date as a UTC instant (`...T..:..:...000Z`).
fn midnight_utc(d: Date) -> String {
    let t = d
        .with_time(Time::MIDNIGHT)
        .assume_offset(dhaka())
        .to_offset(UtcOffset::UTC);
    format!(
        "{}T{:02}:{:02}:{:02}.000Z",
        ymd(t.date()),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn month_day(d: Date) -> String {
    format!("{} {}", d.month(), d.day())
}

fn long_date(d: Date) -> String {
    format!("{}, {}", d.weekday(), month_day(d))
}

/// The most recent workday strictly before `today` (plain yesterday if none).
fn last_workday(today: Date, workdays: &[u8]) -> Date {
    let mut d = today;
    for _ in 0..7 {
        d -= Duration::days(1);
        if workdays.contains(&d.weekday().number_days_from_sunday()) {
            return d;
        }
    }
    today - Duration::days(1)
}

/// `workdays` are day numbers, 0 = Sunday; empty or out-of-range means every day.
pub fn report_window(kind: ReportKind, workdays: &[u8], now: OffsetDateTime) -> WindowArgs {
    let today = now.to_offset(dhaka()).date();
    let workdays: Vec<u8> = workdays.iter().copied().filter(|d| *d <= 6).collect();
    let workdays = if workdays.is_empty() {
        vec![0, 1, 2, 3, 4, 5, 6]
    } else {
        workdays
    };
    let (since, since_label) = match kind {
        ReportKind::Daily => {
            let start = last_workday(today, &workdays);
            let label = if start == today - Duration::days(1) {
                "yesterday".to_string()
            } else {
                start.weekday().to_string()
            };
            (start, label)
        }
        ReportKind::Weekly => {
            let start = today - Duration::days(today.weekday().number_days_from_sunday().into());
            (start, month_day(start))
        }
    };
    WindowArgs {
        kind,
        since: midnight_utc(since),
        since_label,
        today: ymd(today),
        title_date: long_date(today),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn weekly_starts_on_the_dhaka_sunday() {
        // Sat 2026-07-25 20:00 UTC is already Sun 2026-07-26 02:00 in Dhaka.
        let w = report_window(ReportKind::Weekly, &[], datetime!(2026-07-25 20:00 UTC));
        assert_eq!(w.today, "2026-07-26");
        assert_eq!(w.since, "2026-07-25T18:00:00.000Z");
        assert_eq!(w.since_label, "July 26");
        assert_eq!(w.title_date, "Sunday, July 26");
    }

    #[test]
    fn daily_skips_non_workdays() {
        // Sunday 2026-07-26 with Sun-Thu workdays: last workday is Thursday the 23rd.
        let w = report_window(
            ReportKind::Daily,
            &[0, 1, 2, 3, 4],
            datetime!(2026-07-26 06:00 UTC),
        );
        assert_eq!(w.since_label, "Thursday");
        assert_eq!(w.since, "2026-07-22T18:00:00.000Z");
    }

    #[test]
    fn daily_with_no_workdays_is_yesterday() {
        let w = report_window(ReportKind::Daily, &[], datetime!(2026-07-26 06:00 UTC));
        assert_eq!(w.since_label, "yesterday");
    }
}
