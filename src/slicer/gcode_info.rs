//! Datos que los slicers dejan escritos en comentarios dentro del G-code.

use crate::models::print_file::Gcode;

pub(crate) fn read_gcode(text: &str) -> Gcode {
    Gcode {
        text: text.to_string(),
        estimated_minutes: estimated_minutes(text),
        filament_mm: filament_mm(text),
    }
}

/// La duración estimada de la impresión, en minutos, si el G-code la trae.
///
/// Reconoce los formatos más comunes:
/// - PrusaSlicer / OrcaSlicer: `; estimated printing time (normal mode) = 1d 2h 3m 4s`
/// - Cura: `;TIME:5025` (en segundos)
pub(crate) fn estimated_minutes(gcode: &str) -> Option<f64> {
    gcode.lines().find_map(|line| {
        let comment = line.trim().strip_prefix(';')?.trim();
        if let Some(seconds) = comment.strip_prefix("TIME:") {
            return seconds
                .trim()
                .parse::<f64>()
                .ok()
                .map(|seconds| seconds / 60.0);
        }
        let (key, value) = comment.split_once('=')?;
        if key.trim().starts_with("estimated printing time") {
            parse_duration(value)
        } else {
            None
        }
    })
}

/// Los mm de filamento que gasta la impresión, si el G-code lo trae. Con varios extrusores
/// se suman los valores.
///
/// - PrusaSlicer / OrcaSlicer: `; filament used [mm] = 3456.78`
/// - Cura: `;Filament used: 3.45678m` (en metros)
///
/// Se leen los mm y no los gramos porque los gramos dependen de la densidad del perfil
/// (`filament_density` en `slicer/config.ini`, hoy 0, y entonces PrusaSlicer escribe 0 g).
pub(crate) fn filament_mm(gcode: &str) -> Option<f64> {
    // los comentarios están al final (Prusa) o al principio (Cura): se mira todo el archivo
    gcode.lines().find_map(|line| {
        let comment = line.trim().strip_prefix(';')?.trim();
        let (key, value) = comment.split_once(['=', ':'])?;
        let to_mm = match key.trim().to_lowercase().as_str() {
            "filament used [mm]" => 1.0,
            "filament used" => 1000.0, // Cura escribe metros
            _ => return None,
        };
        let mut total = 0.0;
        for part in value.split(',') {
            let part = part.trim();
            let number = part.strip_suffix('m').unwrap_or(part);
            total += number.trim().parse::<f64>().ok()?;
        }
        let millimeters = total * to_mm;
        (millimeters.is_finite() && millimeters > 0.0).then_some(millimeters)
    })
}

/// Lee duraciones como "1d 2h 3m 4s" o "45m 10s" y las pasa a minutos.
fn parse_duration(text: &str) -> Option<f64> {
    let mut minutes = 0.0;
    let mut found = false;
    for part in text.split_whitespace() {
        let unit = part.chars().last()?;
        let number: f64 = part[..part.len() - unit.len_utf8()].parse().ok()?;
        minutes += match unit {
            'd' => number * 24.0 * 60.0,
            'h' => number * 60.0,
            'm' => number,
            's' => number / 60.0,
            _ => return None,
        };
        found = true;
    }
    found.then_some(minutes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prusaslicer_estimate() {
        let gcode = "G1 X10\n; filament used [mm] = 1200\n\
                     ; estimated printing time (normal mode) = 1h 23m 30s\n\
                     ; estimated printing time (silent mode) = 1h 30m 0s\n";
        assert_eq!(estimated_minutes(gcode), Some(83.5));
        assert_eq!(
            estimated_minutes("; estimated printing time (normal mode) = 1d 0h 0m 0s"),
            Some(1440.0)
        );
    }

    #[test]
    fn test_cura_estimate() {
        assert_eq!(
            estimated_minutes(";FLAVOR:Marlin\n;TIME:5400\nG28\n"),
            Some(90.0)
        );
    }

    #[test]
    fn test_prusaslicer_filament() {
        let gcode = "G1 X10\n; filament used [mm] = 3456.78\n; filament used [cm3] = 8.31\n\
                     ; filament used [g] = 0.00\n; filament_density = 0\n";
        assert_eq!(filament_mm(gcode), Some(3456.78));
        assert_eq!(
            filament_mm("; filament used [mm] = 100.5, 200.25\n"),
            Some(300.75)
        );
        assert_eq!(
            filament_mm("  ;   filament used [mm]  =  12.5  \r\n"),
            Some(12.5)
        );
    }

    #[test]
    fn test_cura_filament_is_in_meters() {
        assert_eq!(filament_mm(";Filament used: 3.5m\n"), Some(3500.0));
    }

    #[test]
    fn test_without_filament() {
        assert_eq!(filament_mm(""), None);
        assert_eq!(filament_mm("G1 X10 E0.5\nM84\n"), None);
        // otros comentarios parecidos no cuentan
        assert_eq!(filament_mm("; filament used [cm3] = 8.31\n"), None);
        assert_eq!(filament_mm("; filament_diameter = 1.75\n"), None);
        assert_eq!(filament_mm("filament used [mm] = 99\n"), None);
        for invalid in ["0.00", "-5", "abc", "10, abc", "NaN", "inf", ""] {
            assert_eq!(
                filament_mm(&format!("; filament used [mm] = {invalid}\n")),
                None,
                "{invalid}"
            );
        }
    }

    #[test]
    fn test_without_estimate() {
        assert_eq!(
            estimated_minutes("G28\nG1 X10 ; TIME:no es un comentario de tiempo\n"),
            None
        );
        assert_eq!(
            estimated_minutes("; estimated printing time (normal mode) = pronto"),
            None
        );
        assert_eq!(estimated_minutes(""), None);
    }
}
