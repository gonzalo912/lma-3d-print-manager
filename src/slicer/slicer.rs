use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::SlicerConfig;
use crate::models::print_file::{FileKey, SlicingParameters};

/// Tiempo máximo que PrusaSlicer puede tardar en laminar un modelo antes de cancelarlo.
const SLICE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

impl SlicingParameters {
    /// Las opciones de PrusaSlicer. Van después de `--load` para pisar las del perfil.
    fn arguments(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        if let Some(height) = self.layer_height {
            arguments.extend(["--layer-height".to_string(), height.to_string()]);
        }
        if let Some(percent) = self.infill_percent {
            arguments.extend(["--fill-density".to_string(), format!("{}%", percent)]);
        }
        if let Some(pattern) = self.infill_pattern.as_deref().and_then(prusa_fill_pattern) {
            arguments.extend(["--fill-pattern".to_string(), pattern.to_string()]);
        }
        match self.effective_supports() {
            Some(true) => arguments.push("--support-material".to_string()),
            Some(false) => arguments.push("--no-support-material".to_string()),
            None => {}
        }
        arguments
    }

    fn effective_supports(&self) -> Option<bool> {
        if self.quality.as_deref() == Some("vase") {
            // El modo vaso espiral de PrusaSlicer es incompatible con soportes.
            None
        } else {
            self.supports
        }
    }
}

/// El nombre en PrusaSlicer de cada patrón del formulario (`INFILL_PATTERNS`).
fn prusa_fill_pattern(pattern: &str) -> Option<&'static str> {
    match pattern {
        "rectilíneo" => Some("rectilinear"),
        "giroide" => Some("gyroid"),
        "panal" => Some("honeycomb"),
        "concéntrico" => Some("concentric"),
        "grilla" => Some("grid"),
        _ => None,
    }
}

/// PrusaSlicer lee el modelo directo de donde está guardado y deja el G-code en una
/// carpeta temporal, que se borra al terminar.
pub(crate) fn slice(
    config: &SlicerConfig,
    file: FileKey,
    model_path: &Path,
    parameters: &SlicingParameters,
) -> Result<String, String> {
    let work_dir = env::temp_dir().join(format!("lma-slicer-{}", file));

    let result = slice_in_dir(config, &work_dir, model_path, parameters, SLICE_TIMEOUT);

    let _ = fs::remove_dir_all(&work_dir);

    result
}

fn slice_in_dir(
    config: &SlicerConfig,
    work_dir: &Path,
    model_path: &Path,
    parameters: &SlicingParameters,
    timeout: Duration,
) -> Result<String, String> {
    fs::create_dir_all(work_dir)
        .map_err(|err| format!("no se pudo crear la carpeta temporal: {}", err))?;

    let gcode_path = work_dir.join("model.gcode");

    let mut command = Command::new(&config.program);
    command
        .arg("--export-gcode")
        .arg("--load")
        .arg(&config.profile_path);
    if let Some(preset_path) = parameters
        .quality
        .as_deref()
        .and_then(|preset| config.preset_profile_path(preset))
    {
        command.arg("--load").arg(preset_path);
    }
    let log_path = work_dir.join("slicer.log");
    let log = fs::File::create(&log_path)
        .map_err(|err| format!("no se pudo crear el log del slicer: {}", err))?;
    let mut child = command
        .args(parameters.arguments())
        .arg("--output")
        .arg(&gcode_path)
        .arg(model_path)
        .stdout(log.try_clone().map_err(|err| err.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|err| format!("no se pudo ejecutar '{}': {}", config.program, err))?;

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "el slicer superó {} s y se canceló",
                timeout.as_secs()
            ));
        }
        thread::sleep(POLL_INTERVAL);
    };

    if !status.success() {
        let log = fs::read_to_string(&log_path).unwrap_or_default();
        return Err(format!("el slicer falló: {}", log.trim()));
    }

    fs::read_to_string(&gcode_path)
        .map_err(|err| format!("no se encontró el G-code generado: {}", err))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un tetraedro de 20 mm: el STL válido más chico posible (4 caras).
    const TETRAHEDRON_STL: &str = "solid tetra
facet normal 0 0 0
 outer loop
  vertex 0 0 0
  vertex 0 20 0
  vertex 20 0 0
 endloop
endfacet
facet normal 0 0 0
 outer loop
  vertex 0 0 0
  vertex 20 0 0
  vertex 0 0 20
 endloop
endfacet
facet normal 0 0 0
 outer loop
  vertex 0 0 0
  vertex 0 0 20
  vertex 0 20 0
 endloop
endfacet
facet normal 0 0 0
 outer loop
  vertex 20 0 0
  vertex 0 20 0
  vertex 0 0 20
 endloop
endfacet
endsolid tetra
";

    fn test_file(print_request_id: i64) -> FileKey {
        FileKey {
            print_request_id,
            file_number: 1,
        }
    }

    fn model_on_disk(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = env::temp_dir().join(format!("lma-slicer-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn test_config() -> SlicerConfig {
        SlicerConfig {
            program: "prusa-slicer".to_string(),
            profile_path: "slicer/config.ini".to_string(),
        }
    }

    #[test]
    fn test_slice_fails_if_program_does_not_exist() {
        let config = SlicerConfig {
            program: "programa-que-no-existe".to_string(),
            ..test_config()
        };
        let error = slice(
            &config,
            test_file(9001),
            &model_on_disk("9001.stl", TETRAHEDRON_STL.as_bytes()),
            &SlicingParameters::default(),
        )
        .unwrap_err();
        assert!(error.contains("no se pudo ejecutar"));
    }

    #[test]
    fn test_slice_is_cancelled_after_the_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let script = env::temp_dir().join(format!("lma-fake-slicer-{}.sh", std::process::id()));
        fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let config = SlicerConfig {
            program: script.display().to_string(),
            ..test_config()
        };
        let work_dir = env::temp_dir().join(format!("lma-slicer-timeout-{}", std::process::id()));
        let model = model_on_disk("timeout.stl", TETRAHEDRON_STL.as_bytes());

        let started = Instant::now();
        let error = slice_in_dir(
            &config,
            &work_dir,
            &model,
            &SlicingParameters::default(),
            Duration::from_secs(1),
        )
        .unwrap_err();

        assert!(error.contains("superó"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(20));
        let _ = fs::remove_dir_all(&work_dir);
        let _ = fs::remove_file(&script);
    }

    #[test]
    #[ignore]
    fn test_slice_generates_gcode() {
        let gcode = slice(
            &test_config(),
            test_file(9002),
            &model_on_disk("9002.stl", TETRAHEDRON_STL.as_bytes()),
            &SlicingParameters::default(),
        )
        .unwrap();
        assert!(gcode.contains("estimated printing time"));
    }

    #[test]
    #[ignore]
    fn test_slice_generates_gcode_from_obj() {
        let obj = b"v 0 0 0\nv 20 0 0\nv 0 20 0\nv 0 0 20\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";
        let gcode = slice(
            &test_config(),
            test_file(9004),
            &model_on_disk("9004.obj", obj),
            &SlicingParameters::default(),
        )
        .unwrap();
        assert!(gcode.contains("estimated printing time"));
    }

    #[test]
    fn test_parameters_become_prusaslicer_options() {
        assert!(SlicingParameters::default().arguments().is_empty());

        let parameters = SlicingParameters {
            layer_height: Some(0.2),
            infill_percent: Some(30),
            infill_pattern: Some("panal".to_string()),
            supports: Some(false),
            quality: None,
        };
        assert_eq!(
            parameters.arguments(),
            [
                "--layer-height",
                "0.2",
                "--fill-density",
                "30%",
                "--fill-pattern",
                "honeycomb",
                "--no-support-material",
            ]
        );
        assert_eq!(
            SlicingParameters {
                supports: Some(true),
                ..SlicingParameters::default()
            }
            .arguments(),
            ["--support-material"]
        );
        assert!(
            SlicingParameters {
                quality: Some("vase".to_string()),
                supports: Some(true),
                ..SlicingParameters::default()
            }
            .arguments()
            .is_empty()
        );
    }

    /// Los patrones del formulario tienen que tener todos su nombre en PrusaSlicer.
    #[test]
    fn test_every_form_pattern_has_a_prusaslicer_name() {
        for pattern in crate::models::print_request::INFILL_PATTERNS {
            assert!(prusa_fill_pattern(pattern).is_some(), "{pattern}");
        }
    }

    #[test]
    #[ignore]
    fn test_slice_applies_the_parameters_over_the_profile() {
        let parameters = SlicingParameters {
            infill_percent: Some(35),
            infill_pattern: Some("giroide".to_string()),
            ..SlicingParameters::default()
        };
        let gcode = slice(
            &test_config(),
            test_file(9005),
            &model_on_disk("9005.stl", TETRAHEDRON_STL.as_bytes()),
            &parameters,
        )
        .unwrap();
        assert!(gcode.contains("; fill_density = 35%"));
        assert!(gcode.contains("; fill_pattern = gyroid"));
    }

    #[test]
    #[ignore]
    fn test_slice_applies_quick_preset_profiles() {
        for (preset, expected) in [
            ("rapido", "; layer_height = 0.28"),
            ("solido", "; fill_density = 100%"),
            ("resistente", "; perimeters = 3"),
            ("vase", "; spiral_vase = 1"),
        ] {
            let parameters = SlicingParameters {
                quality: Some(preset.to_string()),
                ..SlicingParameters::default()
            };
            let gcode = slice(
                &test_config(),
                test_file(9010),
                &model_on_disk("9010.stl", TETRAHEDRON_STL.as_bytes()),
                &parameters,
            )
            .unwrap();
            assert!(gcode.contains(expected), "{preset}: falta '{expected}'");
        }
    }

    #[test]
    #[ignore]
    fn test_slice_rejects_invalid_stl() {
        let error = slice(
            &test_config(),
            test_file(9003),
            &model_on_disk("9003.stl", b"esto no es un stl"),
            &SlicingParameters::default(),
        )
        .unwrap_err();
        assert!(error.contains("el slicer falló"));
    }
}
