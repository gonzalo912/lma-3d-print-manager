//! Funciones para mostrar datos en pantalla. No dependen del navegador,
//! así que se pueden testear con `cargo test`.

use crate::calendar::CalendarDate;

/// Un MB acá son 1024 × 1024 bytes, igual que el límite de 50 MB del backend.
const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

/// Convierte un timestamp UTC de SQLite (`"AAAA-MM-DD HH:MM:SS"`) a hora de Argentina (UTC-3).
pub fn utc_to_utc_minus_3(timestamp: &str) -> String {
    let trimmed = timestamp.trim();
    let Some((date_part, time_part)) = trimmed.split_once(' ').or_else(|| trimmed.split_once('T'))
    else {
        return trimmed.to_string();
    };
    let Some(date) = CalendarDate::parse(date_part) else {
        return trimmed.to_string();
    };
    let mut parts = time_part.splitn(3, ':');
    let (Some(hour), Some(minute), Some(second)) = (
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u32>().ok()),
    ) else {
        return trimmed.to_string();
    };
    if hour >= 24 || minute >= 60 || second >= 60 {
        return trimmed.to_string();
    }
    let (local_date, local_hour) = if hour >= 3 {
        (date, hour - 3)
    } else {
        (date.add_days(-1), hour + 21)
    };
    format!(
        "{} {:02}:{:02}:{:02} (UTC-3)",
        local_date.iso(),
        local_hour,
        minute,
        second
    )
}

pub fn local_date(timestamp: &str) -> String {
    let local = utc_to_utc_minus_3(timestamp);
    match local.get(..10).and_then(CalendarDate::parse) {
        Some(date) => date.day_first(),
        None => local,
    }
}

pub fn request_status_label(status: &str) -> (&'static str, &'static str) {
    match status {
        "pendiente" => ("Pendiente de aprobación", "status-pending"),
        "aprobada" => ("Aprobada", "status-approved"),
        "en_ejecucion" => ("En ejecución", "status-running"),
        "finalizada" => ("Finalizada · lista para retirar", "status-done"),
        "rechazada" => ("Rechazada", "status-rejected"),
        "cancelada" => ("Cancelada", "status-cancelled"),
        _ => ("Estado desconocido", "status-pending"),
    }
}

pub fn megabytes(size_bytes: i64) -> String {
    format!("{:.1} MB", size_bytes as f64 / BYTES_PER_MB)
}

/// Cuenta caracteres y no bytes, para no cortar una letra con tilde por la mitad.
pub fn shorten(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let cut: String = text.chars().take(max_chars).collect();
    format!("{}…", cut.trim_end())
}

pub fn in_date_range(timestamp: &str, from: &str, to: &str) -> bool {
    let local = utc_to_utc_minus_3(timestamp);
    let date = local.get(..10).unwrap_or(&local);
    (from.is_empty() || date >= from) && (to.is_empty() || date <= to)
}

pub fn matches_search(text: &str, query: &str) -> bool {
    fold(text).contains(&fold(query.trim()))
}

fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|character| match character {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

pub fn percent(ratio: f64) -> String {
    format!("{:.0} %", ratio * 100.0)
}

pub fn hours(hours: f64) -> String {
    format!("{:.1} h", hours)
}

pub fn grams(grams: f64) -> String {
    if grams >= 1000.0 {
        format!("{:.2} kg", grams / 1000.0)
    } else {
        format!("{:.0} g", grams)
    }
}

pub fn duration(minutes: f64) -> String {
    let total = minutes.round() as i64;
    let sign = if total < 0 { "-" } else { "" };
    let (hours, rest) = (total.abs() / 60, total.abs() % 60);
    match (hours, rest) {
        (0, minutes) => format!("{sign}{minutes} min"),
        (hours, 0) => format!("{sign}{hours} h"),
        (hours, minutes) => format!("{sign}{hours} h {minutes} min"),
    }
}

pub fn period_label(label: &str) -> String {
    let parts: Vec<&str> = label.split('-').collect();
    match parts.as_slice() {
        [year, week] if week.starts_with('W') => {
            format!("Semana {} de {}", week.trim_start_matches('W'), year)
        }
        [year, month] => format!("{}/{}", month, year),
        [year, month, day] => format!("{}/{}/{}", day, month, year),
        _ => label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_in_date_range_uses_argentina_date() {
        assert!(in_date_range("2026-11-18 12:47:17", "", ""));
        assert!(in_date_range(
            "2026-11-18 12:47:17",
            "2026-11-18",
            "2026-11-18"
        ));
        assert!(!in_date_range("2026-11-18 12:47:17", "2026-11-19", ""));
        assert!(!in_date_range("2026-11-18 12:47:17", "", "2026-11-17"));
        assert!(in_date_range("2026-11-19 01:00:00", "", "2026-11-18"));
        assert!(!in_date_range("2026-11-19 01:00:00", "2026-11-19", ""));
    }

    #[test]
    fn test_matches_search_ignores_case_and_accents() {
        assert!(matches_search("Lucía Martínez", "martinez"));
        assert!(matches_search("Núñez", "NUNEZ"));
        assert!(matches_search("LMA-2026-11-00045", "00045"));
        assert!(matches_search("ana@fi.uba.ar", "  FI.UBA "));
        assert!(!matches_search("Tomás Gómez", "martinez"));
    }

    #[test]
    fn test_matches_search_with_empty_query_matches_everything() {
        assert!(matches_search("Ana", ""));
        assert!(matches_search("Ana", "   "));
    }

    #[test]
    fn test_stats_numbers() {
        assert_eq!(percent(0.756), "76 %");
        assert_eq!(hours(2.5), "2.5 h");
        assert_eq!(grams(999.2), "999 g");
        assert_eq!(grams(1250.0), "1.25 kg");
    }

    #[test]
    fn test_duration() {
        assert_eq!(duration(45.4), "45 min");
        assert_eq!(duration(120.0), "2 h");
        assert_eq!(duration(85.0), "1 h 25 min");
        assert_eq!(duration(-10.0), "-10 min");
        assert_eq!(duration(-90.0), "-1 h 30 min");
    }

    #[test]
    fn test_period_label() {
        assert_eq!(period_label("2026-11-16"), "16/11/2026");
        assert_eq!(period_label("2026-W47"), "Semana 47 de 2026");
        assert_eq!(period_label("2026-11"), "11/2026");
        assert_eq!(period_label("2026"), "2026");
    }

    #[test]
    fn test_local_date_uses_argentina_day() {
        assert_eq!(local_date("2026-11-24 15:00:00"), "24/11/2026");
        assert_eq!(local_date("2026-12-01 02:00:00"), "30/11/2026");
        assert_eq!(local_date("sin fecha"), "sin fecha");
    }

    #[test]
    fn test_megabytes() {
        assert_eq!(megabytes(24991484), "23.8 MB");
        assert_eq!(megabytes(0), "0.0 MB");
        assert_eq!(megabytes(1024 * 1024), "1.0 MB");
        assert_eq!(megabytes(50 * 1024 * 1024), "50.0 MB");
    }

    #[test]
    fn test_shorten_short_text_stays_the_same() {
        assert_eq!(
            shorten("el modelo no es válido", 200),
            "el modelo no es válido"
        );
        assert_eq!(shorten("  con espacios \n", 200), "con espacios");
    }

    #[test]
    fn test_shorten_long_text() {
        let long = "a".repeat(500);
        let short = shorten(&long, 200);
        assert_eq!(short.chars().count(), 201);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn test_shorten_counts_characters_not_bytes() {
        assert_eq!(shorten("ñandú", 3), "ñan…");
        assert_eq!(shorten("ñandú", 5), "ñandú");
    }

    #[test]
    fn test_utc_to_utc_minus_3() {
        assert_eq!(
            utc_to_utc_minus_3("2026-11-18 12:47:17"),
            "2026-11-18 09:47:17 (UTC-3)"
        );
        assert_eq!(
            utc_to_utc_minus_3("2026-03-01 01:15:00"),
            "2026-02-28 22:15:00 (UTC-3)"
        );
        assert_eq!(utc_to_utc_minus_3("invalido"), "invalido");
    }
}
