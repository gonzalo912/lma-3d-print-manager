//! Fechas y horas para la agenda. Todo es aritmética simple sobre el calendario
//! gregoriano, así que se puede testear con `cargo test`. Solo `today` y
//! `now_minutes` consultan el reloj del navegador.

pub mod js_sys {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = Date)]
        pub type Date;

        #[wasm_bindgen(constructor, js_class = "Date")]
        pub fn new_0() -> Date;

        #[wasm_bindgen(static_method_of = Date, js_class = "Date", js_name = now)]
        pub fn now() -> f64;

        #[wasm_bindgen(method, js_class = "Date", js_name = getFullYear)]
        pub fn get_full_year(this: &Date) -> f64;

        #[wasm_bindgen(method, js_class = "Date", js_name = getMonth)]
        pub fn get_month(this: &Date) -> u32;

        #[wasm_bindgen(method, js_class = "Date", js_name = getDate)]
        pub fn get_date(this: &Date) -> u32;

        #[wasm_bindgen(method, js_class = "Date", js_name = getHours)]
        pub fn get_hours(this: &Date) -> u32;

        #[wasm_bindgen(method, js_class = "Date", js_name = getMinutes)]
        pub fn get_minutes(this: &Date) -> u32;

        #[wasm_bindgen(method, js_class = "Date", js_name = getSeconds)]
        pub fn get_seconds(this: &Date) -> u32;

        #[wasm_bindgen(method, js_class = "Date", js_name = getDay)]
        pub fn get_day(this: &Date) -> u32;

        #[wasm_bindgen(js_name = Math)]
        pub type Math;

        #[wasm_bindgen(static_method_of = Math, js_class = "Math", js_name = random)]
        pub fn random() -> f64;
    }
}

const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];
const WEEKDAYS: [&str; 7] = [
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
    "domingo",
];
pub const MINUTES_PER_DAY: u32 = 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CalendarDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl CalendarDate {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        let date = Self { year, month, day };
        let valid = (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month);
        valid.then_some(date)
    }

    // Fecha local del navegador.
    pub fn today() -> Self {
        let now = js_sys::Date::new_0();
        Self {
            year: now.get_full_year() as i32,
            month: now.get_month() + 1,
            day: now.get_date(),
        }
    }

    // Lee una fecha "AAAA-MM-DD".
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().splitn(3, '-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let day = parts.next()?.parse().ok()?;
        Self::new(year, month, day)
    }

    // Lee una fecha "DD/MM/AAAA".
    pub fn parse_day_first(text: &str) -> Option<Self> {
        let mut parts = text.trim().splitn(3, '/');
        let day = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let year = parts.next().filter(|year| year.len() == 4)?.parse().ok()?;
        Self::new(year, month, day)
    }

    // formato -> 16/09/2026
    pub fn day_first(self) -> String {
        format!("{:02}/{:02}/{:04}", self.day, self.month, self.year)
    }

    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn add_days(self, days: i64) -> Self {
        from_days_since_epoch(self.days_since_epoch() + days)
    }

    // 0 = lunes ... 6 = domingo.
    pub fn weekday(self) -> usize {
        // El 1/1/1970 fue jueves (índice 3).
        (self.days_since_epoch() + 3).rem_euclid(7) as usize
    }

    pub fn monday_of_week(self) -> Self {
        self.add_days(-(self.weekday() as i64))
    }

    // formato -> Miércoles, 16 de septiembre de 2026
    pub fn long_label(self) -> String {
        capitalize(&format!(
            "{}, {} de {} de {}",
            WEEKDAYS[self.weekday()],
            self.day,
            MONTHS[self.month as usize - 1],
            self.year
        ))
    }

    // formato -> Lunes 14
    pub fn short_label(self) -> String {
        capitalize(&format!("{} {}", WEEKDAYS[self.weekday()], self.day))
    }

    pub fn month_name(self) -> &'static str {
        MONTHS[self.month as usize - 1]
    }

    // Días desde el 1/1/1970 (algoritmo de Howard Hinnant).
    fn days_since_epoch(self) -> i64 {
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month = i64::from(self.month);
        let day_of_year =
            (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

fn from_days_since_epoch(days: i64) -> CalendarDate {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    let year = (year_of_era + era * 400 + i64::from(month <= 2)) as i32;
    CalendarDate { year, month, day }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// Minutos desde la medianoche, en la hora local del navegador.
pub fn now_minutes() -> u32 {
    let now = js_sys::Date::new_0();
    now.get_hours() * 60 + now.get_minutes()
}

// Lee "AAAA-MM-DDTHH:MM", el formato que usa la API de la agenda.
pub fn parse_date_time(text: &str) -> Option<(CalendarDate, u32)> {
    let (date, time) = text.split_once('T')?;
    Some((CalendarDate::parse(date)?, parse_time(time)?))
}

pub fn format_date_time(date: CalendarDate, minutes: u32) -> String {
    format!("{}T{}", date.iso(), format_time(minutes))
}

// Lee "HH:MM" como minutos desde la medianoche.
pub fn parse_time(text: &str) -> Option<u32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let hours: u32 = hours.parse().ok()?;
    let minutes: u32 = minutes.get(..2).unwrap_or(minutes).parse().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

// 570 -> "09:30". Si pasa de medianoche se muestra igual dentro del día.
pub fn format_time(minutes: u32) -> String {
    let minutes = minutes % MINUTES_PER_DAY;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

// 150 -> "2h 30m", 120 -> "2h", 45 -> "45m".
#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> CalendarDate {
        CalendarDate::new(year, month, day).unwrap()
    }

    #[test]
    fn test_parse_and_validate_dates() {
        assert_eq!(CalendarDate::parse("2026-09-16"), Some(date(2026, 9, 16)));
        assert_eq!(CalendarDate::parse("2026-02-29"), None);
        assert_eq!(CalendarDate::parse("2028-02-29"), Some(date(2028, 2, 29)));
        assert_eq!(CalendarDate::parse("16/09/2026"), None);
        assert_eq!(date(2026, 9, 6).iso(), "2026-09-06");
    }

    #[test]
    fn test_day_first_dates() {
        for valid in ["02/12/2026", " 2/12/2026 "] {
            assert_eq!(
                CalendarDate::parse_day_first(valid),
                Some(date(2026, 12, 2))
            );
        }
        for invalid in ["12/30/2026", "29/02/2026", "02/12/26", "2026-12-02", ""] {
            assert_eq!(CalendarDate::parse_day_first(invalid), None, "{invalid}");
        }
        assert_eq!(date(2026, 12, 2).day_first(), "02/12/2026");
    }

    #[test]
    fn test_add_days_crosses_months_and_years() {
        assert_eq!(date(2026, 12, 31).add_days(1), date(2027, 1, 1));
        assert_eq!(date(2026, 3, 1).add_days(-1), date(2026, 2, 28));
        assert_eq!(date(2026, 9, 16).add_days(7), date(2026, 9, 23));
    }

    #[test]
    fn test_weekday_and_monday() {
        // El 16/9/2026 es miércoles.
        assert_eq!(date(2026, 9, 16).weekday(), 2);
        assert_eq!(date(2026, 9, 16).monday_of_week(), date(2026, 9, 14));
        assert_eq!(date(2026, 9, 20).monday_of_week(), date(2026, 9, 14));
        assert_eq!(date(1970, 1, 1).weekday(), 3);
    }

    #[test]
    fn test_labels_are_in_spanish() {
        assert_eq!(
            date(2026, 9, 16).long_label(),
            "Miércoles, 16 de septiembre de 2026"
        );
        assert_eq!(date(2026, 9, 14).short_label(), "Lunes 14");
    }

    #[test]
    fn test_times() {
        assert_eq!(parse_time("09:30"), Some(570));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(format_time(570), "09:30");
    }

    #[test]
    fn test_date_time_round_trip() {
        let parsed = parse_date_time("2026-10-26T13:30").unwrap();
        assert_eq!(parsed, (date(2026, 10, 26), 810));
        assert_eq!(format_date_time(parsed.0, parsed.1), "2026-10-26T13:30");
        assert_eq!(parse_date_time("2026-10-26 13:30"), None);
    }
}
