//! Lectura de cuerpos `multipart/form-data`, el formato con el que el navegador manda
//! un formulario que incluye archivos. El cuerpo viene partido por un separador
//! (el "boundary" que anuncia el header Content-Type):
//!
//! ```text
//! --SEPARADOR\r\n
//! Content-Disposition: form-data; name="email"\r\n
//! \r\n
//! ana@fi.uba.ar\r\n
//! --SEPARADOR\r\n
//! Content-Disposition: form-data; name="stl"; filename="pieza.stl"\r\n
//! Content-Type: application/octet-stream\r\n
//! \r\n
//! <bytes del archivo>\r\n
//! --SEPARADOR--\r\n
//! ```

use std::collections::HashMap;

use crate::utils::error::ApplicationError;

const HEADER_END: &[u8] = b"\r\n\r\n";

#[derive(Debug, PartialEq)]
pub(crate) struct UploadedFile {
    pub(crate) file_name: String,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct MultipartForm {
    pub(crate) fields: HashMap<String, String>,
    pub(crate) files: HashMap<String, UploadedFile>,
}

pub(crate) fn parse_multipart(
    content_type: &str,
    body: &[u8],
) -> Result<MultipartForm, ApplicationError> {
    let boundary = boundary_from_content_type(content_type).ok_or_else(|| {
        bad_request("se esperaba un formulario multipart/form-data con su boundary")
    })?;
    let delimiter = format!("--{}", boundary).into_bytes();
    let next_delimiter = [b"\r\n".as_slice(), &delimiter].concat();

    let mut rest = body
        .strip_prefix(delimiter.as_slice())
        .ok_or_else(|| bad_request("el formulario no empieza con el separador"))?;
    let mut form = MultipartForm::default();

    while !rest.starts_with(b"--") {
        rest = rest
            .strip_prefix(b"\r\n")
            .ok_or_else(|| bad_request("formulario mal formado"))?;

        let header_end = find(rest, HEADER_END)
            .ok_or_else(|| bad_request("una parte del formulario no tiene encabezados"))?;
        let headers = String::from_utf8_lossy(&rest[..header_end]);
        let content_start = header_end + HEADER_END.len();
        let content_length = find(&rest[content_start..], &next_delimiter)
            .ok_or_else(|| bad_request("el formulario termina antes de tiempo"))?;
        let content = &rest[content_start..content_start + content_length];

        let (name, file_name) = disposition_names(&headers)
            .ok_or_else(|| bad_request("una parte del formulario no tiene nombre"))?;
        match file_name {
            Some(file_name) => {
                form.files.insert(
                    name,
                    UploadedFile {
                        file_name,
                        bytes: content.to_vec(),
                    },
                );
            }
            None => {
                let text = String::from_utf8(content.to_vec())
                    .map_err(|_| bad_request(&format!("el campo '{}' no es texto válido", name)))?;
                form.fields.insert(name, text);
            }
        }

        rest = &rest[content_start + content_length + next_delimiter.len()..];
    }

    Ok(form)
}

fn boundary_from_content_type(content_type: &str) -> Option<&str> {
    let mut parts = content_type.split(';');
    if !parts
        .next()?
        .trim()
        .eq_ignore_ascii_case("multipart/form-data")
    {
        return None;
    }
    parts
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, value)| value.trim().trim_matches('"'))
        .filter(|boundary| !boundary.is_empty())
}

fn disposition_names(headers: &str) -> Option<(String, Option<String>)> {
    let disposition = headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case("content-disposition")
            .then_some(value)
    })?;

    let mut name = None;
    let mut file_name = None;
    for parameter in disposition.split(';').skip(1) {
        if let Some((key, value)) = parameter.trim().split_once('=') {
            let value = value.trim().trim_matches('"').to_string();
            match key.trim() {
                "name" => name = Some(value),
                "filename" => file_name = Some(value),
                _ => {}
            }
        }
    }
    Some((name.filter(|name| !name.is_empty())?, file_name))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn bad_request(message: &str) -> ApplicationError {
    ApplicationError::BadRequest(message.to_string())
}

#[cfg(test)]
pub(crate) mod test_support {
    /// Arma un cuerpo multipart con campos de texto y archivos (nombre del campo,
    /// nombre del archivo, bytes).
    pub(crate) fn multipart_body(
        fields: &[(&str, &str)],
        files: &[(&str, &str, &[u8])],
    ) -> (String, Vec<u8>) {
        let boundary = "----LmaTestBoundary";
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!(
                    "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                    boundary, name, value
                )
                .as_bytes(),
            );
        }
        for (name, file_name, bytes) in files {
            body.extend_from_slice(
                format!(
                    "--{}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
                    boundary, name, file_name
                )
                .as_bytes(),
            );
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{}--\r\n", boundary).as_bytes());
        (format!("multipart/form-data; boundary={}", boundary), body)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::multipart_body;
    use super::*;

    #[test]
    fn test_parse_fields_and_file() {
        let stl = [0x00, 0xFF, b'\r', b'\n', b'-', b'-', 0x80];
        let (content_type, body) = multipart_body(
            &[("name", "Ana Pérez"), ("description", "línea 1\r\nlínea 2")],
            &[("stl", "pieza.stl", &stl)],
        );

        let form = parse_multipart(&content_type, &body).unwrap();
        assert_eq!(form.fields["name"], "Ana Pérez");
        assert_eq!(form.fields["description"], "línea 1\r\nlínea 2");
        assert_eq!(form.files["stl"].file_name, "pieza.stl");
        assert_eq!(form.files["stl"].bytes, stl);
    }

    #[test]
    fn test_parse_empty_form() {
        let (content_type, body) = multipart_body(&[], &[]);
        assert_eq!(
            parse_multipart(&content_type, &body).unwrap(),
            MultipartForm::default()
        );
    }

    #[test]
    fn test_boundary_from_content_type() {
        assert_eq!(
            boundary_from_content_type("multipart/form-data; boundary=abc"),
            Some("abc")
        );
        assert_eq!(
            boundary_from_content_type("Multipart/Form-Data; charset=utf-8; boundary=\"a b\""),
            Some("a b")
        );
        assert_eq!(boundary_from_content_type("multipart/form-data"), None);
        assert_eq!(
            boundary_from_content_type("application/x-www-form-urlencoded"),
            None
        );
    }

    #[test]
    fn test_rejects_malformed_bodies() {
        let content_type = "multipart/form-data; boundary=X";
        assert!(parse_multipart(content_type, b"name=Ana").is_err());
        assert!(
            parse_multipart(
                content_type,
                b"--X\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nhola"
            )
            .is_err()
        );
        assert!(
            parse_multipart(
                content_type,
                b"--X\r\nContent-Disposition: form-data\r\n\r\nhola\r\n--X--"
            )
            .is_err()
        );
        assert!(parse_multipart("text/plain", b"--X--").is_err());
    }

    #[test]
    fn test_text_field_must_be_utf8() {
        let body = b"--X\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n\xFF\r\n--X--";
        assert!(parse_multipart("multipart/form-data; boundary=X", body).is_err());
    }
}
