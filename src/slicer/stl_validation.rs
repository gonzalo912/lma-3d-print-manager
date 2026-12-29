//! Validación de archivos de modelos 3D para el sistema de gestión de impresoras LMA.
//! Valida los archivos que suben los solicitantes:
//! tamaño, nombre, extensión y geometría.

use std::cmp::Ordering;
use std::io::Cursor;
use stl_io::IndexedMesh;

use crate::config::max_upload_bytes;
use crate::models::print_file::ModelFormat;
use crate::utils::ApplicationError;

const MAX_FILENAME_LENGTH: usize = 255;
const HEADER_SIZE: usize = 80;
const TRIANGLE_COUNT_SIZE: usize = 4;
const BYTES_PER_TRIANGLE: u64 = 50;

/// Metadatos sobre un archivo de modelo validado. Las medidas están en mm, redondeadas a 2 decimales.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StlMetadata {
    pub(crate) name: String,
    pub(crate) format: ModelFormat,
    pub(crate) file_size_bytes: usize,
    pub(crate) width: f64,
    pub(crate) depth: f64,
    pub(crate) height: f64,
}

/// Enum para los errores de validación del modelo.
#[derive(Debug, PartialEq)]
pub(crate) enum StlError {
    InvalidName,
    IncorrectExtension,
    EmptyFile,
    FileTooLarge,
    InvalidStl,
    NoTriangles,
    InvalidCoordinates,
    NoVolume,
}

impl std::fmt::Display for StlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StlError::InvalidName => write!(f, "El nombre del archivo no es válido"),
            StlError::IncorrectExtension => {
                write!(f, "El archivo debe tener extensión .stl u .obj")
            }
            StlError::EmptyFile => write!(f, "El archivo está vacío"),
            StlError::FileTooLarge => write!(f, "El archivo supera el tamaño máximo permitido"),
            StlError::InvalidStl => write!(f, "No se pudo leer el archivo 3D"),
            StlError::NoTriangles => write!(f, "El archivo no contiene triángulos"),
            StlError::InvalidCoordinates => write!(f, "El modelo tiene coordenadas inválidas"),
            StlError::NoVolume => write!(f, "El modelo tiene una dimensión igual a cero"),
        }
    }
}

impl std::error::Error for StlError {}

/// Coordenada mínima y máxima de la pieza en cada eje.
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

impl Bounds {
    fn new() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    fn include(&mut self, vertex: [f32; 3]) -> Result<(), StlError> {
        for (axis, &coordinate) in vertex.iter().enumerate() {
            if !coordinate.is_finite() {
                return Err(StlError::InvalidCoordinates);
            }
            if coordinate < self.min[axis] {
                self.min[axis] = coordinate;
            }
            if coordinate > self.max[axis] {
                self.max[axis] = coordinate;
            }
        }
        Ok(())
    }
}

/// Validación profunda de un archivo STL u OBJ, devolviendo sus metadatos o el motivo por el que fue rechazado.
/// El tamaño se verifica primero, antes de leer el contenido.
pub(crate) fn validate_stl(
    file_name: &str,
    bytes: &[u8],
    max_size: usize,
) -> Result<StlMetadata, StlError> {
    if bytes.is_empty() {
        return Err(StlError::EmptyFile);
    }

    if bytes.len() > max_size {
        return Err(StlError::FileTooLarge);
    }

    let name = clean_name(file_name)?;
    let format = ModelFormat::from_file_name(&name).ok_or(StlError::IncorrectExtension)?;
    if name.len() == format.extension().len() + 1 {
        return Err(StlError::InvalidName);
    }

    let bounds = match format {
        ModelFormat::Stl => stl_bounds(bytes)?,
        ModelFormat::Obj => obj_bounds(bytes)?,
    };

    let width = bounds.max[0] - bounds.min[0];
    let depth = bounds.max[1] - bounds.min[1];
    let height = bounds.max[2] - bounds.min[2];

    if !width.is_finite() || !depth.is_finite() || !height.is_finite() {
        return Err(StlError::InvalidCoordinates);
    }

    let width = round_to_hundredths(width);
    let depth = round_to_hundredths(depth);
    let height = round_to_hundredths(height);

    if width <= 0.0 || depth <= 0.0 || height <= 0.0 {
        return Err(StlError::NoVolume);
    }

    Ok(StlMetadata {
        name,
        format,
        file_size_bytes: bytes.len(),
        width,
        depth,
        height,
    })
}

fn round_to_hundredths(value: f32) -> f64 {
    (f64::from(value) * 100.0).round() / 100.0
}

fn clean_name(name: &str) -> Result<String, StlError> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim();

    if name.is_empty()
        || name.chars().count() > MAX_FILENAME_LENGTH
        || name.chars().any(|c| c.is_control())
    {
        return Err(StlError::InvalidName);
    }

    Ok(name.to_string())
}

// ---------- STL ----------

fn stl_bounds(bytes: &[u8]) -> Result<Bounds, StlError> {
    let mesh = read_stl(bytes)?;

    if mesh.faces.is_empty() {
        return Err(StlError::NoTriangles);
    }

    let mut bounds = Bounds::new();

    for face in &mesh.faces {
        for index in face.vertices {
            let vertex = mesh.vertices[index];
            bounds.include([vertex.0[0], vertex.0[1], vertex.0[2]])?;
        }
    }

    Ok(bounds)
}

fn read_stl(bytes: &[u8]) -> Result<IndexedMesh, StlError> {
    // Algunos programas escriben STLs binarios cuyo encabezado empieza con "solid", lo que hace
    // que el lector piense que el archivo es ASCII. Si el tamaño coincide con un STL binario, borra esa palabra.
    if has_binary_format(bytes) && bytes.starts_with(b"solid") {
        let mut fixed = bytes.to_vec();
        fixed[0] = b' ';
        return stl_io::read_stl(&mut Cursor::new(fixed)).map_err(|_| StlError::InvalidStl);
    }

    stl_io::read_stl(&mut Cursor::new(bytes)).map_err(|_| StlError::InvalidStl)
}

fn has_binary_format(bytes: &[u8]) -> bool {
    let triangles_start = HEADER_SIZE + TRIANGLE_COUNT_SIZE;

    if bytes.len() < triangles_start {
        return false;
    }

    let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);

    let expected_size = triangles_start as u64 + u64::from(count) * BYTES_PER_TRIANGLE;

    bytes.len() as u64 >= expected_size
}

// ---------- OBJ ----------

/// Lee un archivo OBJ y mide los vértices usados por sus caras.
/// Solo importan las líneas `v` (vértice) y `f` (cara); el resto (normales, texturas, grupos,
/// materiales, comentarios) se ignora.
fn obj_bounds(bytes: &[u8]) -> Result<Bounds, StlError> {
    let text = std::str::from_utf8(bytes).map_err(|_| StlError::InvalidStl)?;

    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut used_indexes: Vec<usize> = Vec::new();
    let mut face_count = 0usize;

    for line in text.lines() {
        let mut parts = line.split_whitespace();

        match parts.next() {
            Some("v") => {
                let mut coordinates = [0f32; 3];
                for coordinate in coordinates.iter_mut() {
                    *coordinate = parts
                        .next()
                        .and_then(|token| token.parse::<f32>().ok())
                        .ok_or(StlError::InvalidStl)?;
                }
                vertices.push(coordinates);
            }
            Some("f") => {
                let mut corners = 0;
                for token in parts {
                    // Una esquina se ve como "7", "7/2", "7//3" o "7/2/3": solo importa el primer número.
                    let raw_index: i64 = token
                        .split('/')
                        .next()
                        .and_then(|number| number.parse().ok())
                        .ok_or(StlError::InvalidStl)?;

                    // Los índices positivos empiezan en 1; los negativos cuentan hacia atrás desde el último vértice.
                    let index = match raw_index.cmp(&0) {
                        Ordering::Greater => raw_index - 1,
                        Ordering::Less => vertices.len() as i64 + raw_index,
                        Ordering::Equal => return Err(StlError::InvalidStl),
                    };
                    if index < 0 {
                        return Err(StlError::InvalidStl);
                    }

                    used_indexes.push(index as usize);
                    corners += 1;
                }
                if corners < 3 {
                    return Err(StlError::InvalidStl);
                }
                face_count += 1;
            }
            _ => {}
        }
    }

    if face_count == 0 {
        return Err(StlError::NoTriangles);
    }

    let mut bounds = Bounds::new();

    for index in used_indexes {
        let vertex = vertices.get(index).ok_or(StlError::InvalidStl)?;
        bounds.include(*vertex)?;
    }

    Ok(bounds)
}

pub(crate) fn check_model(file_name: &str, bytes: &[u8]) -> Result<(), ApplicationError> {
    let limit = usize::try_from(max_upload_bytes()).unwrap_or(usize::MAX);
    validate_stl(file_name, bytes, limit)
        .map(|_| ())
        .map_err(|error| ApplicationError::BadRequest(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_check_model() {
        let valid_stl = b"solid tetrahedro\n\
            facet normal 0 0 -1\n\
            outer loop\n\
                vertex 0 0 0\n\
                vertex 1 0 0\n\
                vertex 0 1 0\n\
            endloop\n\
            endfacet\n\
            facet normal 0 -1 0\n\
            outer loop\n\
                vertex 0 0 0\n\
                vertex 0 0 1\n\
                vertex 1 0 0\n\
            endloop\n\
            endfacet\n\
            facet normal -1 0 0\n\
            outer loop\n\
                vertex 0 0 0\n\
                vertex 0 1 0\n\
                vertex 0 0 1\n\
            endloop\n\
            endfacet\n\
            facet normal 1 1 1\n\
            outer loop\n\
                vertex 1 0 0\n\
                vertex 0 1 0\n\
                vertex 0 0 1\n\
            endloop\n\
            endfacet\n\
            endsolid tetrahedro\n";

        assert!(check_model("pieza.stl", valid_stl).is_ok());
        assert!(check_model("PIEZA.STL", valid_stl).is_ok());
        assert!(
            check_model(
                "pieza.obj",
                b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\nf 1 2 4\n"
            )
            .is_ok()
        );
        assert!(check_model("pieza.obj", valid_stl).is_err());
        assert!(check_model("pieza.txt", valid_stl).is_err());
        assert!(check_model("pieza.stl", b"").is_err());
        assert!(check_model("", valid_stl).is_err());
    }

    const LIMIT: usize = 1_000_000;

    type Triangle = [[f32; 3]; 3];

    /// Los 12 triángulos de una caja con una esquina en el origen.
    fn box_triangles(width: f32, depth: f32, height: f32) -> Vec<Triangle> {
        let v = [
            [0.0, 0.0, 0.0],
            [width, 0.0, 0.0],
            [width, depth, 0.0],
            [0.0, depth, 0.0],
            [0.0, 0.0, height],
            [width, 0.0, height],
            [width, depth, height],
            [0.0, depth, height],
        ];
        let faces = [
            (0, 2, 1),
            (0, 3, 2),
            (4, 5, 6),
            (4, 6, 7),
            (0, 1, 5),
            (0, 5, 4),
            (1, 2, 6),
            (1, 6, 5),
            (2, 3, 7),
            (2, 7, 6),
            (3, 0, 4),
            (3, 4, 7),
        ];
        faces.iter().map(|&(a, b, c)| [v[a], v[b], v[c]]).collect()
    }

    fn ascii_stl(triangles: &[Triangle]) -> Vec<u8> {
        let mut text = String::from("solid test\n");
        for triangle in triangles {
            text.push_str("facet normal 0 0 -1\n outer loop\n");
            for v in triangle {
                text.push_str(&format!("  vertex {} {} {}\n", v[0], v[1], v[2]));
            }
            text.push_str(" endloop\nendfacet\n");
        }
        text.push_str("endsolid test\n");
        text.into_bytes()
    }

    fn binary_stl(header: &str, triangles: &[Triangle]) -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_SIZE];
        bytes[..header.len()].copy_from_slice(header.as_bytes());
        bytes.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
        for triangle in triangles {
            for _ in 0..3 {
                bytes.extend_from_slice(&0f32.to_le_bytes()); // normal
            }
            for vertex in triangle {
                for coordinate in vertex {
                    bytes.extend_from_slice(&coordinate.to_le_bytes());
                }
            }
            bytes.extend_from_slice(&0u16.to_le_bytes()); // attribute byte count
        }
        bytes
    }

    fn ascii_box() -> Vec<u8> {
        ascii_stl(&box_triangles(10.1, 20.25, 5.333333))
    }

    fn obj_box(width: f32, depth: f32, height: f32) -> Vec<u8> {
        format!(
            "# box\no box\n\
             v 0 0 0\nv {w} 0 0\nv {w} {d} 0\nv 0 {d} 0\n\
             v 0 0 {h}\nv {w} 0 {h}\nv {w} {d} {h}\nv 0 {d} {h}\n\
             vn 0 0 1\nvt 0 0\n\
             f 1 2 3 4\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n",
            w = width,
            d = depth,
            h = height
        )
        .into_bytes()
    }

    // ---------- size ----------

    #[test]
    fn rejects_empty_file() {
        assert_eq!(
            validate_stl("piece.stl", &[], LIMIT),
            Err(StlError::EmptyFile)
        );
    }

    #[test]
    fn rejects_file_greater_than_limit() {
        let bytes = ascii_box();

        assert_eq!(
            validate_stl("piece.stl", &bytes, bytes.len() - 1),
            Err(StlError::FileTooLarge)
        );
    }

    #[test]
    fn accepts_file_just_at_limit() {
        let bytes = ascii_box();

        assert!(validate_stl("piece.stl", &bytes, bytes.len()).is_ok());
    }

    // Size is checked before name
    #[test]
    fn size_checked_before_name() {
        // With invalid name too, the error reported is size.
        assert_eq!(
            validate_stl("piece.txt", &[], LIMIT),
            Err(StlError::EmptyFile)
        );
        assert_eq!(
            validate_stl("piece.txt", &[1u8; 20], 10),
            Err(StlError::FileTooLarge)
        );
    }

    // ---------- name and extension ----------

    #[test]
    fn rejects_wrong_extension() {
        assert_eq!(
            validate_stl("piece.txt", &ascii_box(), LIMIT),
            Err(StlError::IncorrectExtension)
        );
        // DXF is a very rough vectorized format; the LMA does not accept it.
        assert_eq!(
            validate_stl("piece.dxf", &ascii_box(), LIMIT),
            Err(StlError::IncorrectExtension)
        );
    }

    #[test]
    fn rejects_name_that_is_only_the_extension() {
        assert_eq!(
            validate_stl(".stl", &ascii_box(), LIMIT),
            Err(StlError::InvalidName)
        );
        assert_eq!(
            validate_stl(".obj", &obj_box(1.0, 1.0, 1.0), LIMIT),
            Err(StlError::InvalidName)
        );
    }

    #[test]
    fn rejects_empty_or_folder_ending_name() {
        let bytes = ascii_box();

        assert_eq!(validate_stl("", &bytes, LIMIT), Err(StlError::InvalidName));
        assert_eq!(
            validate_stl("folder/", &bytes, LIMIT),
            Err(StlError::InvalidName)
        );
    }

    #[test]
    fn rejects_name_greater_than_limit() {
        let name = format!("{}.stl", "a".repeat(MAX_FILENAME_LENGTH));

        assert_eq!(
            validate_stl(&name, &ascii_box(), LIMIT),
            Err(StlError::InvalidName)
        );
    }

    #[test]
    fn rejects_control_characters_in_name() {
        assert_eq!(
            validate_stl("pie\nza.stl", &ascii_box(), LIMIT),
            Err(StlError::InvalidName)
        );
    }

    #[test]
    fn extension_is_case_insensitive_and_path_is_dropped() {
        let metadata = validate_stl("C:\\mis piezas\\PIECE.STL", &ascii_box(), LIMIT).unwrap();

        assert_eq!(metadata.name, "PIECE.STL");
        assert_eq!(metadata.format, ModelFormat::Stl);
    }

    // ---------- STL content ----------

    #[test]
    fn measures_ascii_stl() {
        let metadata = validate_stl("piece.stl", &ascii_box(), LIMIT).unwrap();

        assert_eq!(metadata.width, 10.1);
        assert_eq!(metadata.depth, 20.25);
        assert_eq!(metadata.height, 5.33);
    }

    #[test]
    fn measures_binary_stl() {
        let bytes = binary_stl("model", &box_triangles(10.0, 20.0, 5.0));
        let metadata = validate_stl("piece.stl", &bytes, LIMIT).unwrap();

        assert_eq!(metadata.file_size_bytes, bytes.len());
        assert_eq!(
            (metadata.width, metadata.depth, metadata.height),
            (10.0, 20.0, 5.0)
        );
    }

    #[test]
    fn accepts_binary_stl_whose_header_starts_with_solid() {
        let bytes = binary_stl("solid exported by a CAD", &box_triangles(10.0, 20.0, 5.0));

        assert!(validate_stl("piece.stl", &bytes, LIMIT).is_ok());
    }

    #[test]
    fn rejects_not_valid_stl() {
        assert_eq!(
            validate_stl("piece.stl", b"esto no es un stl", LIMIT),
            Err(StlError::InvalidStl)
        );
    }

    #[test]
    fn rejects_stl_without_triangles() {
        let bytes = b"solid empty\nendsolid empty\n";

        assert_eq!(
            validate_stl("piece.stl", bytes, LIMIT),
            Err(StlError::NoTriangles)
        );
    }

    #[test]
    fn rejects_piece_without_volume() {
        // All the points on the same plane: height = 0.
        let flat = ascii_stl(&box_triangles(10.0, 10.0, 0.0));

        assert_eq!(
            validate_stl("piece.stl", &flat, LIMIT),
            Err(StlError::NoVolume)
        );
    }

    #[test]
    fn rejects_a_measure_that_rounds_to_zero() {
        // 0.004 mm tall: useless for printing and the database would reject it.
        let thin = ascii_stl(&box_triangles(10.0, 10.0, 0.004));

        assert_eq!(
            validate_stl("piece.stl", &thin, LIMIT),
            Err(StlError::NoVolume)
        );
    }

    #[test]
    fn rejects_invalid_coordinates() {
        let mut triangles = box_triangles(10.0, 20.0, 5.0);
        triangles[0][0][0] = f32::NAN;
        let bytes = binary_stl("model", &triangles);

        assert_eq!(
            validate_stl("piece.stl", &bytes, LIMIT),
            Err(StlError::InvalidCoordinates)
        );
    }

    // ---------- OBJ content ----------

    #[test]
    fn measures_obj() {
        let metadata = validate_stl("piece.obj", &obj_box(10.5, 20.0, 5.0), LIMIT).unwrap();

        assert_eq!(metadata.format, ModelFormat::Obj);
        assert_eq!(
            (metadata.width, metadata.depth, metadata.height),
            (10.5, 20.0, 5.0)
        );
    }

    #[test]
    fn obj_accepts_slashed_and_negative_indexes() {
        let bytes = b"v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\n\
                      f 1/1/1 2//2 3/3\nf -4 -3 -1\nf 1 2 4\n";

        let metadata = validate_stl("piece.obj", bytes, LIMIT).unwrap();

        assert_eq!(
            (metadata.width, metadata.depth, metadata.height),
            (10.0, 10.0, 10.0)
        );
    }

    #[test]
    fn obj_ignores_vertices_that_no_face_uses() {
        // A stray vertex far away must not make the piece look bigger.
        let mut bytes = obj_box(10.0, 10.0, 10.0);
        bytes.extend_from_slice(b"v 5000 5000 5000\n");

        let metadata = validate_stl("piece.obj", &bytes, LIMIT).unwrap();

        assert_eq!(metadata.width, 10.0);
    }

    #[test]
    fn obj_rejects_file_without_faces() {
        assert_eq!(
            validate_stl("piece.obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\n", LIMIT),
            Err(StlError::NoTriangles)
        );
    }

    #[test]
    fn obj_rejects_broken_content() {
        // not text
        assert_eq!(
            validate_stl("piece.obj", &[0xff, 0xfe, 0x00, 0x01], LIMIT),
            Err(StlError::InvalidStl)
        );
        // vertex with a missing coordinate
        assert_eq!(
            validate_stl("piece.obj", b"v 0 0\nf 1 1 1\n", LIMIT),
            Err(StlError::InvalidStl)
        );
        // face pointing to a vertex that does not exist
        assert_eq!(
            validate_stl("piece.obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 9\n", LIMIT),
            Err(StlError::InvalidStl)
        );
        // face with less than 3 corners
        assert_eq!(
            validate_stl("piece.obj", b"v 0 0 0\nv 1 0 0\nf 1 2\n", LIMIT),
            Err(StlError::InvalidStl)
        );
        // index 0 does not exist in OBJ
        assert_eq!(
            validate_stl("piece.obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 0 1 2\n", LIMIT),
            Err(StlError::InvalidStl)
        );
    }

    #[test]
    fn obj_rejects_invalid_coordinates_and_flat_pieces() {
        assert_eq!(
            validate_stl(
                "piece.obj",
                b"v 0 0 0\nv 1 0 0\nv 0 nan 0\nf 1 2 3\n",
                LIMIT
            ),
            Err(StlError::InvalidCoordinates)
        );
        assert_eq!(
            validate_stl("piece.obj", &obj_box(10.0, 10.0, 0.0), LIMIT),
            Err(StlError::NoVolume)
        );
    }
}
