use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, Timelike, Utc};

use super::time_range::TimeRange;
use crate::constants::model_constants::{LAB_HOURS, LAST_SUGGESTED_START_MINUTES};

/// Los horarios propuestos se redondean a múltiplos de estos minutos.
const ROUNDING_MINUTES: i64 = 5;

/// Cuándo hay alguien en el laboratorio para arrancar una impresión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LabHours {
    /// De lunes (0) a domingo (6): (apertura, cierre), o `None` si ese día está cerrado.
    pub(crate) days: [Option<(NaiveTime, NaiveTime)>; 7],
    /// La última sugerencia del día arranca estos minutos antes del cierre.
    pub(crate) last_start_minutes: i64,
}

impl LabHours {
    /// El horario del laboratorio (`LAB_HOURS` en model_constants.rs).
    pub(crate) fn standard() -> Self {
        Self::from_hours(&LAB_HOURS, LAST_SUGGESTED_START_MINUTES)
    }

    pub(crate) fn from_hours(hours: &[Option<(u32, u32)>; 7], last_start_minutes: i64) -> Self {
        let time =
            |hour: u32| NaiveTime::from_hms_opt(hour.min(23), 0, 0).unwrap_or(NaiveTime::MIN);
        Self {
            days: hours.map(|day| day.map(|(opening, closing)| (time(opening), time(closing)))),
            last_start_minutes,
        }
    }

    fn open_hours(&self, day: NaiveDate) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let (opening, closing) = self.days[day.weekday().num_days_from_monday() as usize]?;
        Some((
            day.and_time(opening).and_utc(),
            day.and_time(closing).and_utc(),
        ))
    }

    /// Hasta cuándo se sugiere arrancar una impresión ese día: el cierre menos
    /// `last_start_minutes` (con cierre a las 22, la última sugerencia arranca a las 21:45),
    /// para no demorar a los operadores.
    fn start_window(&self, day: NaiveDate) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let (first, closing) = self.open_hours(day)?;
        let last = closing - Duration::minutes(self.last_start_minutes.max(0));
        (first <= last).then_some((first, last))
    }

    /// Si un operador puede arrancar una impresión a esa hora: dentro del horario del
    /// laboratorio, cierre incluido (a mano se puede poner a imprimir hasta las 22).
    pub(crate) fn allows_start(&self, start: DateTime<Utc>) -> bool {
        self.open_hours(start.date_naive())
            .is_some_and(|(opening, closing)| opening <= start && start <= closing)
    }
}

// Busca el primer turno libre desde `current_time`, según el horario del laboratorio de
// cada día. La impresión puede terminar después del cierre (lo que se limita es la hora de
// arranque) y los horarios se redondean a múltiplos de 5 minutos.
pub(crate) fn find_available_slot(
    current_time: DateTime<Utc>,
    duration_minutes: u32,
    hours: &LabHours,
    occupied_slots: &[TimeRange],
) -> Option<TimeRange> {
    let duration = Duration::minutes(i64::from(duration_minutes));
    if duration_minutes == 0 {
        return None;
    }

    let current_time = round_up(current_time);
    let first_day = current_time.date_naive();
    let latest_occupied_day = occupied_slots
        .iter()
        .map(|slot| match slot {
            TimeRange::Absolute { end, .. } => end.date_naive(),
        })
        .max()
        .unwrap_or(first_day)
        .max(first_day);
    let last_day = latest_occupied_day + Duration::days(7);
    let mut day = first_day;

    while day <= last_day {
        if let Some((opening, last_start)) = hours.start_window(day) {
            let mut candidate_start = current_time.max(opening);

            loop {
                let candidate_end = candidate_start + duration;
                if candidate_start > last_start {
                    break;
                }

                let overlapping_end = occupied_slots.iter().find_map(|slot| match slot {
                    TimeRange::Absolute { start, end }
                        if candidate_start < *end && *start < candidate_end =>
                    {
                        Some(*end)
                    }
                    _ => None,
                });

                match overlapping_end {
                    Some(end) => candidate_start = round_up(end),
                    None => {
                        return Some(TimeRange::Absolute {
                            start: candidate_start,
                            end: candidate_end,
                        });
                    }
                }
            }
        }

        day += Duration::days(1);
    }

    None
}

/// Redondea hacia arriba al múltiplo de `ROUNDING_MINUTES` siguiente, sin segundos.
fn round_up(time: DateTime<Utc>) -> DateTime<Utc> {
    let truncated = time
        .with_second(0)
        .and_then(|time| time.with_nanosecond(0))
        .unwrap_or(time);
    let extra = if truncated < time { 1 } else { 0 };
    let minutes = i64::from(truncated.minute()) + extra;
    let rounded = (minutes + ROUNDING_MINUTES - 1) / ROUNDING_MINUTES * ROUNDING_MINUTES;
    truncated + Duration::minutes(rounded - i64::from(truncated.minute()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// De lunes a viernes en el horario indicado, sugiriendo hasta el cierre mismo.
    fn weekday_hours(opening: u32, closing: u32) -> LabHours {
        let day = Some((opening, closing));
        LabHours::from_hours(&[day, day, day, day, day, None, None], 0)
    }

    fn absolute(start: DateTime<Utc>, end: DateTime<Utc>) -> TimeRange {
        TimeRange::Absolute { start, end }
    }

    /// Lunes 9 de noviembre de 2026 a la hora indicada.
    fn monday(hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 9, hour, minute, 0).unwrap()
    }

    /// Martes 10 de noviembre de 2026 a la hora indicada.
    fn tuesday(hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 10, hour, minute, 0).unwrap()
    }

    /// Miércoles 11 de noviembre de 2026 a la hora indicada.
    fn wednesday(hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 11, hour, minute, 0).unwrap()
    }

    fn start_of(slot: Option<TimeRange>) -> DateTime<Utc> {
        match slot {
            Some(TimeRange::Absolute { start, .. }) => start,
            other => panic!("se esperaba un turno, hubo {other:?}"),
        }
    }

    #[test]
    fn finds_next_open_day_after_hours() {
        let current = Utc.with_ymd_and_hms(2026, 10, 30, 18, 0, 0).unwrap();
        let slot = find_available_slot(current, 60, &weekday_hours(9, 17), &[]).unwrap();

        assert_eq!(
            slot,
            absolute(
                Utc.with_ymd_and_hms(2026, 11, 2, 9, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2026, 11, 2, 10, 0, 0).unwrap(),
            )
        );
    }

    #[test]
    fn moves_candidate_past_overlapping_reservation() {
        let current = Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap();
        let occupied = [absolute(
            current,
            Utc.with_ymd_and_hms(2026, 10, 26, 11, 0, 0).unwrap(),
        )];
        let slot = find_available_slot(current, 60, &weekday_hours(9, 17), &occupied).unwrap();

        assert_eq!(
            slot,
            absolute(
                Utc.with_ymd_and_hms(2026, 10, 26, 11, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2026, 10, 26, 12, 0, 0).unwrap(),
            )
        );
    }

    #[test]
    fn waits_for_opening_and_rounds_minutes() {
        let hours = weekday_hours(13, 20);
        assert_eq!(
            start_of(find_available_slot(monday(9, 0), 60, &hours, &[])),
            monday(13, 0)
        );

        let slot = find_available_slot(monday(14, 2), 60, &hours, &[]).unwrap();
        assert_eq!(slot, absolute(monday(14, 5), monday(15, 5)));

        let occupied = [absolute(monday(13, 0), monday(15, 23))];
        assert_eq!(
            start_of(find_available_slot(monday(13, 0), 30, &hours, &occupied)),
            monday(15, 25)
        );
    }

    #[test]
    fn long_print_may_end_after_closing_but_not_start_after() {
        let hours = weekday_hours(13, 20);
        // Una impresión de 10 h puede empezar a las 19:00 y terminar al otro día.
        assert_eq!(
            start_of(find_available_slot(monday(19, 0), 600, &hours, &[])),
            monday(19, 0)
        );

        // Pasado el cierre del viernes, la próxima apertura es el lunes siguiente.
        let friday_night = Utc.with_ymd_and_hms(2026, 11, 13, 20, 30, 0).unwrap();
        assert_eq!(
            start_of(find_available_slot(friday_night, 60, &hours, &[])),
            Utc.with_ymd_and_hms(2026, 11, 16, 13, 0, 0).unwrap()
        );
    }

    #[test]
    fn lab_hours_change_by_day_and_last_start_is_15_minutes_before_closing() {
        let lab = LabHours::standard();
        // El lunes cierra a las 22: lo último arranca a las 21:45.
        assert_eq!(
            start_of(find_available_slot(monday(21, 45), 60, &lab, &[])),
            monday(21, 45)
        );
        // Más tarde ya no: el martes abre recién a las 14.
        assert_eq!(
            start_of(find_available_slot(monday(21, 46), 60, &lab, &[])),
            tuesday(14, 0)
        );
        // El martes cierra a las 20: a las 19:50 hay que esperar al miércoles a las 13.
        assert_eq!(
            start_of(find_available_slot(tuesday(19, 50), 60, &lab, &[])),
            wednesday(13, 0)
        );

        assert!(lab.allows_start(monday(13, 0)));
        // A mano se puede arrancar hasta el cierre mismo, aunque no se sugiera.
        assert!(lab.allows_start(monday(21, 50)));
        assert!(lab.allows_start(monday(22, 0)));
        assert!(!lab.allows_start(monday(22, 5)));
        assert!(!lab.allows_start(tuesday(13, 30)));
        // El viernes abre a las 14.
        let friday = |hour, minute| Utc.with_ymd_and_hms(2026, 11, 13, hour, minute, 0).unwrap();
        assert!(!lab.allows_start(friday(13, 15)));
        assert!(lab.allows_start(friday(14, 0)));
        assert!(!lab.allows_start(friday(20, 5)));
        assert!(!lab.allows_start(Utc.with_ymd_and_hms(2026, 11, 14, 15, 0, 0).unwrap()));
    }

    #[test]
    fn next_job_starts_when_the_previous_one_ends() {
        // El margen de enfriado y retiro ya está en la duración de cada turno.
        let occupied = [absolute(monday(13, 0), monday(15, 0))];
        assert_eq!(
            start_of(find_available_slot(
                monday(13, 0),
                60,
                &LabHours::standard(),
                &occupied
            )),
            monday(15, 0)
        );
    }
}
