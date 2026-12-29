//! Formato de fecha y hora con el que la agenda se guarda en la base y viaja al frontend.

use chrono::{DateTime, NaiveDateTime, Utc};

pub(crate) const AGENDA_DATE_TIME_FORMAT: &str = "%Y-%m-%dT%H:%M";

pub(crate) fn parse_agenda_date_time(text: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(text.trim(), AGENDA_DATE_TIME_FORMAT)
        .ok()
        .map(|date_time| date_time.and_utc())
}

pub(crate) fn format_agenda_date_time(date_time: DateTime<Utc>) -> String {
    date_time.format(AGENDA_DATE_TIME_FORMAT).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_agenda_date_time() {
        assert_eq!(
            parse_agenda_date_time("2026-10-26T09:30"),
            Some(Utc.with_ymd_and_hms(2026, 10, 26, 9, 30, 0).unwrap())
        );
        assert_eq!(parse_agenda_date_time("26/10/2026 09:30"), None);
    }

    #[test]
    fn formats_agenda_date_time() {
        let date_time = Utc.with_ymd_and_hms(2026, 10, 26, 9, 30, 0).unwrap();
        assert_eq!(format_agenda_date_time(date_time), "2026-10-26T09:30");
    }
}
