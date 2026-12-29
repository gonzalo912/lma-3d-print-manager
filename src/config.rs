use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::utils::error::ApplicationError;

/// Tamaño máximo de cualquier archivo subido (STL, OBJ o G-code). Es el mismo valor para el
/// alta de la subida, para el cuerpo de cada petición y para la validación del modelo.
pub(crate) const DEFAULT_MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;

/// El tope de subida se lee una vez al arrancar (`MAX_UPLOAD_BYTES`) y lo usan el framing
/// HTTP y las validaciones, que no reciben la configuración por parámetro.
static MAX_UPLOAD_BYTES: OnceLock<u64> = OnceLock::new();

pub(crate) fn set_max_upload_bytes(bytes: u64) {
    let _ = MAX_UPLOAD_BYTES.set(bytes);
}

pub(crate) fn max_upload_bytes() -> u64 {
    MAX_UPLOAD_BYTES
        .get()
        .copied()
        .unwrap_or(DEFAULT_MAX_UPLOAD_BYTES)
}

/// Lee un archivo .env sin modificar las variables del proceso.
pub(crate) fn load_dotenv_file(path: &Path) -> HashMap<String, String> {
    let Ok(content) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    parse_dotenv(&content)
}

pub(crate) fn load_dotenv() -> HashMap<String, String> {
    load_dotenv_file(Path::new(".env"))
}

pub(crate) fn parse_dotenv(content: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }
        let value = unquote_env_value(raw_value.trim());
        values.insert(key.to_string(), value);
    }
    values
}

fn unquote_env_value(value: &str) -> String {
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        return value[1..value.len() - 1].to_string();
    }
    value.to_string()
}

/// Busca primero en las variables de entorno del proceso y, si no está, en el `.env`.
/// Si existe `NAME_FILE` (Docker secrets), se lee el valor del archivo y tiene prioridad.
pub(crate) fn lookup_env(dotenv: &HashMap<String, String>, name: &str) -> Option<String> {
    let file_variable = format!("{}_FILE", name);
    let file_path = env::var(&file_variable)
        .ok()
        .or_else(|| dotenv.get(&file_variable).cloned());
    if let Some(secret) = file_path.as_deref().and_then(read_secret_file) {
        return Some(secret);
    }
    env::var(name).ok().or_else(|| dotenv.get(name).cloned())
}

/// Lee un secreto desde un archivo, como lo monta Docker en `/run/secrets/...`. Un archivo
/// vacío o ilegible se trata como ausente.
fn read_secret_file(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    Some(content.trim_end_matches(['\r', '\n']).to_string())
}

#[derive(Debug)]
pub(crate) struct ServerConfiguration {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) database_url: String,
    pub(crate) static_dir: PathBuf,
    pub(crate) files_dir: PathBuf,
    pub(crate) cors_allowed_origin: Option<String>,
    pub(crate) max_upload_bytes: u64,
}

impl ServerConfiguration {
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn load_from_environment_variables() -> Result<Self, ApplicationError> {
        Self::from_lookup(|name| lookup_env(&HashMap::new(), name))
    }

    pub(crate) fn load_from_dotenv(
        dotenv: &HashMap<String, String>,
    ) -> Result<Self, ApplicationError> {
        Self::from_lookup(|name| lookup_env(dotenv, name))
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ApplicationError> {
        let host = get("HOST").unwrap_or_else(|| "0.0.0.0".to_string());

        let port = get("PORT")
            .unwrap_or_else(|| "8080".to_string())
            .parse::<u16>()
            .unwrap_or(8080);

        let database_url = get("DATABASE_URL")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                ApplicationError::InternalServerError(
                    "DATABASE_URL no está definida. Configurá la variable de entorno DATABASE_URL con el esquema postgres:// o postgresql://".to_string(),
                )
            })?;
        if !database_url.starts_with("postgres://") && !database_url.starts_with("postgresql://") {
            return Err(ApplicationError::InternalServerError(format!(
                "DATABASE_URL debe usar el esquema postgres:// o postgresql://, se recibió: {}",
                database_url
            )));
        }

        let static_dir = get("STATIC_DIR").unwrap_or_else(|| "frontend/dist".to_string());

        let files_dir = get("FILES_DIR").unwrap_or_else(|| "data/files".to_string());

        let cors_allowed_origin = optional_value(get("CORS_ALLOWED_ORIGIN"))
            .map(|origin| origin.trim_end_matches('/').to_string());

        let max_upload_bytes = parse_max_upload_bytes(get("MAX_UPLOAD_BYTES"));

        Ok(Self {
            host,
            port,
            database_url,
            static_dir: PathBuf::from(static_dir),
            files_dir: PathBuf::from(files_dir),
            cors_allowed_origin,
            max_upload_bytes,
        })
    }

    pub(crate) fn get_address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

pub(crate) struct SlicerConfig {
    pub(crate) program: String,
    pub(crate) profile_path: String,
}

impl SlicerConfig {
    pub(crate) fn load_from_dotenv(dotenv: &HashMap<String, String>) -> Self {
        Self::from_lookup(|name| lookup_env(dotenv, name))
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let program = get("SLICER_PROGRAM").unwrap_or_else(|| "prusa-slicer".to_string());
        let profile_path = get("SLICER_PROFILE").unwrap_or_else(|| "slicer/config.ini".to_string());
        SlicerConfig {
            program,
            profile_path,
        }
    }

    /// Devuelve la ruta al `.ini` de una configuración rápida conocida
    pub(crate) fn preset_profile_path(&self, preset: &str) -> Option<PathBuf> {
        let file = match preset {
            "rapido" => "rapido.ini",
            "solido" => "solido.ini",
            "resistente" => "resistente.ini",
            "vase" => "vase.ini",
            _ => return None,
        };
        let base_dir = Path::new(&self.profile_path)
            .parent()
            .unwrap_or_else(|| Path::new(""));
        Some(base_dir.join("presets").join(file))
    }
}

fn parse_max_upload_bytes(value: Option<String>) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|bytes| (1..=u64::from(u32::MAX)).contains(bytes))
        .unwrap_or(DEFAULT_MAX_UPLOAD_BYTES)
}

const DEFAULT_SESSION_HOURS: i64 = 8;

/// Datos del superadmin inicial (solo se usan si todavía no existe), duración de las sesiones
/// y si la cookie de sesión lleva el atributo `Secure`.
pub(crate) struct AuthConfig {
    pub(crate) admin_username: String,
    pub(crate) admin_email: String,
    pub(crate) admin_password: Option<String>,
    pub(crate) session_hours: i64,
    pub(crate) cookie_secure: bool,
}

impl AuthConfig {
    #[cfg(test)]
    pub(crate) fn load_from_environment_variables() -> Self {
        Self::from_lookup(|name| lookup_env(&HashMap::new(), name))
    }

    pub(crate) fn load_from_dotenv(dotenv: &HashMap<String, String>) -> Self {
        Self::from_lookup(|name| lookup_env(dotenv, name))
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let admin_username = get("ADMIN_USERNAME").unwrap_or_else(|| "LMAFIUBA".to_string());
        let admin_email = get("ADMIN_EMAIL").unwrap_or_else(|| "lab.ma@fi.uba.ar".to_string());
        let admin_password = optional_value(get("ADMIN_PASSWORD"));
        let session_hours = parse_session_hours(get("SESSION_HOURS"));
        let public_url = optional_value(get("PUBLIC_URL")).unwrap_or_default();
        let cookie_secure = parse_cookie_secure(get("COOKIE_SECURE"), &public_url);

        AuthConfig {
            admin_username,
            admin_email,
            admin_password,
            session_hours,
            cookie_secure,
        }
    }
}

fn parse_session_hours(value: Option<String>) -> i64 {
    value
        .and_then(|text| text.trim().parse::<i64>().ok())
        .filter(|hours| *hours > 0)
        .unwrap_or(DEFAULT_SESSION_HOURS)
}

/// `COOKIE_SECURE` manda si está definida. Si no, la cookie es `Secure` solo cuando la página
/// se publica por HTTPS: así en `http://localhost` el navegador la acepta y detrás del proxy
/// HTTPS no viaja nunca en claro.
fn parse_cookie_secure(value: Option<String>, public_url: &str) -> bool {
    match value
        .as_deref()
        .map(|text| text.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("true" | "1" | "yes" | "on") => true,
        Some("false" | "0" | "no" | "off") => false,
        _ => public_url.to_ascii_lowercase().starts_with("https://"),
    }
}

const DEFAULT_SMTP_PORT: u16 = 587;
pub(crate) const DEFAULT_PUBLIC_URL: &str = "http://localhost:8080";
/// Correo institucional predeterminado del laboratorio para el envío de notificaciones.
pub(crate) const LAB_EMAIL_FROM: &str = "lab.ma@fi.uba.ar";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SmtpTlsMode {
    StartTls,
    Tls,
    None,
}

/// Configuración para el envío de correos por SMTP. Si `smtp_host` es `None`, el envío
/// real queda deshabilitado y las notificaciones solo quedan registradas en la base.
/// Si `smtp_host` es `"mock"`, el servidor levanta un SMTP de juguete local para pruebas/demos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EmailConfig {
    pub(crate) smtp_host: Option<String>,
    pub(crate) smtp_port: u16,
    pub(crate) smtp_user: Option<String>,
    pub(crate) smtp_password: Option<String>,
    pub(crate) from_address: String,
    pub(crate) smtp_tls: SmtpTlsMode,
    pub(crate) public_url: String,
}

impl EmailConfig {
    #[cfg(test)]
    pub(crate) fn load_from_environment_variables() -> Self {
        Self::from_lookup(|name| lookup_env(&HashMap::new(), name))
    }

    pub(crate) fn load_from_dotenv(dotenv: &HashMap<String, String>) -> Self {
        Self::from_lookup(|name| lookup_env(dotenv, name))
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let smtp_host = optional_value(get("SMTP_HOST"));
        let smtp_port = parse_smtp_port(get("SMTP_PORT"));
        let smtp_user = optional_value(get("SMTP_USER"));
        let smtp_password = optional_value(get("SMTP_PASSWORD"));
        let from_address =
            optional_value(get("SMTP_FROM")).unwrap_or_else(|| LAB_EMAIL_FROM.to_string());
        let smtp_tls = parse_smtp_tls(get("SMTP_TLS"));
        let public_url = optional_value(get("PUBLIC_URL"))
            .unwrap_or_else(|| DEFAULT_PUBLIC_URL.to_string())
            .trim_end_matches('/')
            .to_string();

        EmailConfig {
            smtp_host,
            smtp_port,
            smtp_user,
            smtp_password,
            from_address,
            smtp_tls,
            public_url,
        }
    }

    pub(crate) fn is_mock(&self) -> bool {
        self.smtp_host
            .as_deref()
            .is_some_and(|host| host.trim().eq_ignore_ascii_case("mock"))
    }
}

fn optional_value(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn parse_smtp_port(value: Option<String>) -> u16 {
    value
        .and_then(|text| text.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
        .unwrap_or(DEFAULT_SMTP_PORT)
}

fn parse_smtp_tls(value: Option<String>) -> SmtpTlsMode {
    match value
        .as_deref()
        .map(|text| text.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("tls" | "smtps" | "implicit") => SmtpTlsMode::Tls,
        Some("none" | "plain" | "off") => SmtpTlsMode::None,
        _ => SmtpTlsMode::StartTls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        unsafe {
            env::remove_var("DATABASE_URL");
        }
        let dotenv = parse_dotenv("DATABASE_URL=postgres://localhost/test\n");
        let config = ServerConfiguration::load_from_dotenv(&dotenv).unwrap();
        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.port, 8080);
        assert_eq!(config.database_url, "postgres://localhost/test");
        assert_eq!(config.static_dir, PathBuf::from("frontend/dist"));
        assert_eq!(config.files_dir, PathBuf::from("data/files"));
        assert_eq!(config.cors_allowed_origin, None);
    }

    #[test]
    fn test_default_auth_config() {
        let config = AuthConfig::load_from_environment_variables();
        assert_eq!(config.admin_username, "LMAFIUBA");
        assert_eq!(config.admin_email, "lab.ma@fi.uba.ar");
        assert_eq!(config.admin_password, None);
        assert_eq!(config.session_hours, 8);
        assert!(!config.cookie_secure);
    }

    #[test]
    fn test_cookie_secure_follows_public_url_unless_overridden() {
        let secure = |pairs: &[(&str, &str)]| {
            AuthConfig::from_lookup(|name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            })
            .cookie_secure
        };
        assert!(secure(&[("PUBLIC_URL", "https://lma.fi.uba.ar")]));
        assert!(!secure(&[("PUBLIC_URL", "http://localhost:8080")]));
        assert!(!secure(&[]));
        assert!(secure(&[
            ("PUBLIC_URL", "HTTPS://lma.fi.uba.ar"),
            ("COOKIE_SECURE", "")
        ]));
        assert!(secure(&[
            ("PUBLIC_URL", "http://localhost:8080"),
            ("COOKIE_SECURE", "true")
        ]));
        assert!(!secure(&[
            ("PUBLIC_URL", "https://lma.fi.uba.ar"),
            ("COOKIE_SECURE", "off")
        ]));
    }

    #[test]
    fn test_parse_max_upload_bytes() {
        assert_eq!(parse_max_upload_bytes(None), DEFAULT_MAX_UPLOAD_BYTES);
        assert_eq!(
            parse_max_upload_bytes(Some(" 1048576 ".to_string())),
            1_048_576
        );
        for invalid in ["", "0", "-5", "abc", "4294967296"] {
            assert_eq!(
                parse_max_upload_bytes(Some(invalid.to_string())),
                DEFAULT_MAX_UPLOAD_BYTES
            );
        }
    }

    #[test]
    fn test_parse_session_hours() {
        assert_eq!(parse_session_hours(Some("12".to_string())), 12);
        assert_eq!(parse_session_hours(None), 8);
        for invalid in ["abc", "0", "-3", ""] {
            assert_eq!(parse_session_hours(Some(invalid.to_string())), 8);
        }
    }

    #[test]
    fn test_default_email_config() {
        let config = EmailConfig::load_from_environment_variables();
        assert_eq!(config.from_address, "lab.ma@fi.uba.ar");
        assert_eq!(config.smtp_port, 587);
        assert_eq!(config.smtp_tls, SmtpTlsMode::StartTls);
        assert_eq!(config.public_url, DEFAULT_PUBLIC_URL);
    }

    #[test]
    fn test_public_url_has_no_trailing_slash() {
        let public_url = |value: &str| {
            EmailConfig::from_lookup(|name| (name == "PUBLIC_URL").then(|| value.to_string()))
                .public_url
        };
        assert_eq!(public_url(" https://lma.example/ "), "https://lma.example");
        assert_eq!(public_url("  "), DEFAULT_PUBLIC_URL);
    }

    #[test]
    fn test_parse_smtp_port_and_tls() {
        assert_eq!(parse_smtp_port(Some("465".to_string())), 465);
        assert_eq!(parse_smtp_port(Some("1025".to_string())), 1025);
        for invalid in ["", "0", "-1", "abc"] {
            assert_eq!(parse_smtp_port(Some(invalid.to_string())), 587);
        }

        assert_eq!(parse_smtp_tls(None), SmtpTlsMode::StartTls);
        assert_eq!(
            parse_smtp_tls(Some("starttls".to_string())),
            SmtpTlsMode::StartTls
        );
        assert_eq!(parse_smtp_tls(Some("TLS".to_string())), SmtpTlsMode::Tls);
        assert_eq!(parse_smtp_tls(Some("none".to_string())), SmtpTlsMode::None);
    }

    #[test]
    fn test_get_address() {
        let config = ServerConfiguration {
            host: "127.0.0.1".to_string(),
            port: 3000,
            database_url: "postgres://lma_user:test_password@localhost:5432/lma_test".to_string(),
            static_dir: PathBuf::from("frontend/dist"),
            files_dir: PathBuf::from("data/files"),
            cors_allowed_origin: None,
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
        };
        assert_eq!(config.get_address(), "127.0.0.1:3000")
    }

    #[test]
    fn test_parse_dotenv_and_email_mock() {
        let dotenv = parse_dotenv(
            r#"
            # comentario
            SMTP_HOST=mock
            export SMTP_FROM="otro@fi.uba.ar"
            EMPTY=
            MALFORMED_LINE
            PORT='9090'
            DATABASE_URL=postgres://localhost/test
            "#,
        );
        assert_eq!(dotenv.get("SMTP_HOST").map(String::as_str), Some("mock"));
        assert_eq!(
            dotenv.get("SMTP_FROM").map(String::as_str),
            Some("otro@fi.uba.ar")
        );
        assert_eq!(dotenv.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(dotenv.get("PORT").map(String::as_str), Some("9090"));
        assert!(!dotenv.contains_key("MALFORMED_LINE"));

        let email = EmailConfig::load_from_dotenv(&dotenv);
        assert!(email.is_mock());
        assert_eq!(email.from_address, "otro@fi.uba.ar");

        let default_from = EmailConfig::load_from_dotenv(&parse_dotenv("SMTP_HOST=mailhog"));
        assert_eq!(default_from.from_address, "lab.ma@fi.uba.ar");

        let server = ServerConfiguration::load_from_dotenv(&dotenv).unwrap();
        assert_eq!(server.port, 9090);
    }

    #[test]
    fn test_is_mock_case_insensitive() {
        let mut config = EmailConfig::load_from_environment_variables();
        assert!(!config.is_mock());
        config.smtp_host = Some("MOCK".to_string());
        assert!(config.is_mock());
        config.smtp_host = Some("smtp.fi.uba.ar".to_string());
        assert!(!config.is_mock());
    }

    #[test]
    fn test_lookup_env_supports_file_secrets() {
        let dir = env::temp_dir().join(format!("lma-secret-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let secret_path = dir.join("admin_password");
        fs::write(&secret_path, "SuperSecretPassword123!\n").unwrap();

        let mut dotenv = HashMap::new();
        dotenv.insert(
            "ADMIN_PASSWORD".to_string(),
            "valor-en-texto-plano".to_string(),
        );
        dotenv.insert(
            "ADMIN_PASSWORD_FILE".to_string(),
            secret_path.display().to_string(),
        );
        let resolved = lookup_env(&dotenv, "ADMIN_PASSWORD");

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(resolved.as_deref(), Some("SuperSecretPassword123!"));
    }

    #[test]
    fn test_read_secret_file_treats_missing_or_empty_as_absent() {
        assert_eq!(read_secret_file("   "), None);
        assert_eq!(read_secret_file("/no/existe/secreto"), None);
    }

    #[test]
    fn test_slicer_preset_profile_path() {
        let local = SlicerConfig {
            program: "prusa-slicer".to_string(),
            profile_path: "slicer/config.ini".to_string(),
        };
        assert_eq!(
            local.preset_profile_path("rapido"),
            Some(PathBuf::from("slicer/presets/rapido.ini"))
        );
        assert_eq!(
            local.preset_profile_path("vase"),
            Some(PathBuf::from("slicer/presets/vase.ini"))
        );
        assert_eq!(local.preset_profile_path("../etc/passwd"), None);

        let docker = SlicerConfig {
            program: "prusa-slicer".to_string(),
            profile_path: "/app/slicer/config.ini".to_string(),
        };
        assert_eq!(
            docker.preset_profile_path("resistente"),
            Some(PathBuf::from("/app/slicer/presets/resistente.ini"))
        );
    }
}
