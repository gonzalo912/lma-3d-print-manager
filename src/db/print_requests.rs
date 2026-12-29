use std::collections::HashMap;

use crate::db::types::{DbArguments, DbConnection, DbDriver};
use sqlx::AssertSqlSafe;
use sqlx::query::QueryAs;

use std::path::PathBuf;

use super::Database;
use super::database::{Transaction, begin_write};
use super::file_store::FileStore;
#[cfg(test)]
use super::notifications::insert_notification;
use crate::models::print_file::{FileKey, Gcode, SlicingParameters, StlFile};
#[cfg(test)]
use crate::models::print_request::ticket_code;
use crate::models::print_request::{
    NewPrintRequest, Piece, PrintParameters, PrintRequest, PrintRequestDetail, UpdatedParameters,
};
use crate::models::status::{GcodeOrigin, PieceStatus, PrintRequestStatus, SlicingStatus};

#[cfg(test)]
use crate::models::print_request::NewPrintFile;
use crate::utils::error::ApplicationError;

/// Columnas que se insertan al crear una solicitud (sin id ni created_at, que genera la base).
const INSERT_COLUMNS: &str = "name, email, description, material, layer_height, \
     infill_percent, infill_pattern, supports, orientation, quality, params_unknown";
const INSERT_PLACEHOLDERS: &str = "$1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11";
/// Columnas que se leen de vuelta: los campos de `PrintRequestRow`.
const REQUEST_COLUMNS: &str = "id, name, email, description, created_at, status, material, \
     layer_height, infill_percent, infill_pattern, supports, orientation, quality, params_unknown, \
     material_updated, layer_height_updated, infill_percent_updated, infill_pattern_updated, \
     supports_updated, orientation_updated, quality_updated, rejection_reason";

/// Una fila de `print_requests`. Es un struct y no una tupla porque sqlx no lee tuplas
/// de más de 16 columnas. Los nombres de los campos son los de las columnas.
#[derive(sqlx::FromRow)]
struct PrintRequestRow {
    id: i64,
    name: String,
    email: String,
    description: String,
    created_at: String,
    status: String,
    material: Option<String>,
    layer_height: Option<f64>,
    infill_percent: Option<i64>,
    infill_pattern: Option<String>,
    supports: Option<bool>,
    orientation: Option<String>,
    quality: Option<String>,
    params_unknown: bool,
    material_updated: Option<String>,
    layer_height_updated: Option<f64>,
    infill_percent_updated: Option<i64>,
    infill_pattern_updated: Option<String>,
    supports_updated: Option<bool>,
    orientation_updated: Option<String>,
    quality_updated: Option<String>,
    rejection_reason: Option<String>,
}

fn row_to_print_request(row: PrintRequestRow) -> Result<PrintRequest, ApplicationError> {
    Ok(PrintRequest {
        id: row.id,
        name: row.name,
        email: row.email,
        description: row.description,
        created_at: row.created_at,
        status: PrintRequestStatus::parse(&row.status)?,
        rejection_reason: row.rejection_reason,
        parameters: PrintParameters {
            material: row.material,
            layer_height: row.layer_height,
            infill_percent: row.infill_percent,
            infill_pattern: row.infill_pattern,
            supports: row.supports,
            orientation: row.orientation,
            quality: row.quality,
            params_unknown: row.params_unknown,
        },
        updated_parameters: UpdatedParameters {
            material: row.material_updated,
            layer_height: row.layer_height_updated,
            infill_percent: row.infill_percent_updated,
            infill_pattern: row.infill_pattern_updated,
            supports: row.supports_updated,
            orientation: row.orientation_updated,
            quality: row.quality_updated,
        },
    })
}

/// Liga los campos de una solicitud nueva a los placeholders de `INSERT_COLUMNS`,
/// en el mismo orden. Se usa en las dos variantes de inserción.
fn bind_new_request<'q, O>(
    query: QueryAs<'q, DbDriver, O, DbArguments>,
    new_request: &'q NewPrintRequest,
) -> QueryAs<'q, DbDriver, O, DbArguments> {
    let parameters = &new_request.parameters;
    query
        .bind(&new_request.name)
        .bind(&new_request.email)
        .bind(&new_request.description)
        .bind(parameters.material.as_deref())
        .bind(parameters.layer_height)
        .bind(parameters.infill_percent)
        .bind(parameters.infill_pattern.as_deref())
        .bind(parameters.supports)
        .bind(parameters.orientation.as_deref())
        .bind(parameters.quality.as_deref())
        .bind(parameters.params_unknown)
}

/// Columnas que se leen de un archivo, en el orden de `StlFileRow`.
pub(super) const FILE_COLUMNS: &str = "print_request_id, file_number, file_name, size_bytes, \
     created_at, slicing_status, slicing_error, gcode_origin, estimated_minutes";

type StlFileRow = (
    i64,            // print_request_id
    i64,            // file_number
    String,         // file_name
    i64,            // size_bytes
    String,         // created_at
    String,         // slicing_status
    Option<String>, // slicing_error
    String,         // gcode_origin
    Option<f64>,    // estimated_minutes
);

fn row_to_stl_file(
    (
        print_request_id,
        file_number,
        file_name,
        size_bytes,
        created_at,
        slicing_status,
        slicing_error,
        gcode_origin,
        estimated_minutes,
    ): StlFileRow,
) -> Result<StlFile, ApplicationError> {
    Ok(StlFile {
        print_request_id,
        file_number,
        file_name,
        size_bytes,
        created_at,
        slicing_status: SlicingStatus::parse(&slicing_status)?,
        slicing_error,
        gcode_origin: GcodeOrigin::parse(&gcode_origin)?,
        estimated_minutes,
    })
}

const PIECE_COLUMNS: &str = "print_request_id, piece_number, file_number, status";

type PieceRow = (i64, i64, i64, String);

type SlicingParametersRow = (
    Option<f64>,
    Option<i64>,
    Option<String>,
    Option<bool>,
    Option<String>,
);

fn row_to_piece(
    (_, piece_number, file_number, status): PieceRow,
) -> Result<Piece, ApplicationError> {
    Ok(Piece {
        piece_number,
        file_number,
        status: PieceStatus::parse(&status)?,
    })
}

impl Database {
    pub fn list_print_requests(&self) -> Result<Vec<PrintRequest>, ApplicationError> {
        let list_query = format!("SELECT {REQUEST_COLUMNS} FROM print_requests ORDER BY id DESC");
        let rows: Vec<PrintRequestRow> = self
            .runtime
            .block_on(sqlx::query_as(AssertSqlSafe(list_query)).fetch_all(&self.pool))?;
        rows.into_iter()
            .map(row_to_print_request)
            .collect::<Result<Vec<PrintRequest>, ApplicationError>>()
    }

    /// Todas las solicitudes con sus archivos y piezas. Son tres consultas en total
    /// (no tres por solicitud): se traen todos los archivos y piezas y se reparten acá.
    pub fn list_print_requests_with_files(
        &self,
    ) -> Result<Vec<PrintRequestDetail>, ApplicationError> {
        let requests = self.list_print_requests()?;

        let files_query = format!(
            "SELECT {FILE_COLUMNS} FROM print_files ORDER BY print_request_id, file_number"
        );
        let pieces_query =
            format!("SELECT {PIECE_COLUMNS} FROM pieces ORDER BY print_request_id, piece_number");
        let (file_rows, piece_rows): (Vec<StlFileRow>, Vec<PieceRow>) =
            self.runtime.block_on(async {
                let files = sqlx::query_as(AssertSqlSafe(files_query))
                    .fetch_all(&self.pool)
                    .await?;
                let pieces = sqlx::query_as(AssertSqlSafe(pieces_query))
                    .fetch_all(&self.pool)
                    .await?;
                Ok::<_, sqlx::Error>((files, pieces))
            })?;

        let mut files_by_request: HashMap<i64, Vec<StlFile>> = HashMap::new();
        for row in file_rows {
            let file = row_to_stl_file(row)?;
            files_by_request
                .entry(file.print_request_id)
                .or_default()
                .push(file);
        }
        let mut pieces_by_request: HashMap<i64, Vec<Piece>> = HashMap::new();
        for (print_request_id, piece_number, file_number, status) in piece_rows {
            let piece = row_to_piece((print_request_id, piece_number, file_number, status))?;
            pieces_by_request
                .entry(print_request_id)
                .or_default()
                .push(piece);
        }

        Ok(requests
            .into_iter()
            .map(|request| {
                let files = files_by_request.remove(&request.id).unwrap_or_default();
                let pieces = pieces_by_request.remove(&request.id).unwrap_or_default();
                (request, files, pieces)
            })
            .collect())
    }

    pub(crate) fn get_slicing_parameters(
        &self,
        print_request_id: i64,
    ) -> Result<Option<SlicingParameters>, ApplicationError> {
        self.runtime.block_on(async {
            let mut connection = self.pool.acquire().await?;
            Ok(slicing_parameters(&mut connection, print_request_id).await?)
        })
    }

    /// Solo para los tests: agrega un archivo, con el número siguiente, a una solicitud
    /// ya creada. En la aplicación los archivos llegan por la transferencia por chunks.
    #[cfg(test)]
    pub(crate) fn save_stl(
        &self,
        print_request_id: i64,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<StlFile, ApplicationError> {
        self.runtime.block_on(async {
            let mut transaction = begin_write(&self.pool).await?;
            let (file_number,): (i64,) = sqlx::query_as(
                "SELECT COALESCE(MAX(file_number), 0) + 1 FROM print_files WHERE print_request_id = $1",
            )
            .bind(print_request_id)
            .fetch_one(&mut *transaction)
            .await?;
            let key = FileKey { print_request_id, file_number };
            let row = self.insert_test_file(&mut transaction, key, file_name, bytes).await?;
            transaction.commit().await?;
            row_to_stl_file(row)
        })
    }

    #[cfg(test)]
    async fn insert_test_file(
        &self,
        connection: &mut DbConnection,
        key: FileKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<StlFileRow, ApplicationError> {
        let model_path = FileStore::model_path(key, file_name);
        self.files.write(&model_path, bytes)?;
        let query = format!(
            "INSERT INTO print_files (print_request_id, file_number, file_name, model_path, size_bytes) \
             VALUES ($1, $2, $3, $4, $5) RETURNING {FILE_COLUMNS}"
        );
        Ok(sqlx::query_as(AssertSqlSafe(query))
            .bind(key.print_request_id)
            .bind(key.file_number)
            .bind(file_name)
            .bind(&model_path)
            .bind(bytes.len() as i64)
            .fetch_one(&mut *connection)
            .await?)
    }

    pub(crate) fn get_file(&self, key: FileKey) -> Result<Option<StlFile>, ApplicationError> {
        let query = format!(
            "SELECT {FILE_COLUMNS} FROM print_files WHERE print_request_id = $1 AND file_number = $2"
        );
        let row: Option<StlFileRow> = self.runtime.block_on(
            sqlx::query_as(AssertSqlSafe(query))
                .bind(key.print_request_id)
                .bind(key.file_number)
                .fetch_optional(&self.pool),
        )?;
        row.map(row_to_stl_file).transpose()
    }

    fn file_paths(
        &self,
        key: FileKey,
    ) -> Result<Option<(String, Option<String>)>, ApplicationError> {
        Ok(self.runtime.block_on(
            sqlx::query_as(
                "SELECT model_path, gcode_path FROM print_files WHERE print_request_id = $1 AND file_number = $2",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .fetch_optional(&self.pool),
        )?)
    }

    pub(crate) fn get_stl(&self, key: FileKey) -> Result<Option<Vec<u8>>, ApplicationError> {
        match self.file_paths(key)? {
            Some((model_path, _)) => Ok(Some(self.files.read(&model_path)?)),
            None => Ok(None),
        }
    }

    /// Dónde está el modelo en disco, para que el slicer lo lea sin copiarlo.
    pub(crate) fn model_location(&self, key: FileKey) -> Result<Option<PathBuf>, ApplicationError> {
        Ok(self
            .file_paths(key)?
            .map(|(model_path, _)| self.files.absolute(&model_path)))
    }

    #[cfg(test)]
    pub(crate) fn get_gcode(&self, key: FileKey) -> Result<Option<String>, ApplicationError> {
        match self.file_paths(key)? {
            Some((_, Some(gcode_path))) => {
                let bytes = self.files.read(&gcode_path)?;
                Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn save_slicing_error(
        &self,
        key: FileKey,
        message: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE print_files SET slicing_status = 'error', slicing_error = $1 \
                    WHERE print_request_id = $2 AND file_number = $3 AND gcode_origin = 'auto'",
            )
            .bind(message)
            .bind(key.print_request_id)
            .bind(key.file_number)
            .execute(&self.pool),
        )?;
        Ok(())
    }

    pub(crate) fn pending_stl_keys(&self) -> Result<Vec<FileKey>, ApplicationError> {
        let rows: Vec<(i64, i64)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT print_request_id, file_number FROM print_files \
                 WHERE slicing_status = 'pending' ORDER BY print_request_id, file_number",
            )
            .fetch_all(&self.pool),
        )?;
        Ok(rows
            .into_iter()
            .map(|(print_request_id, file_number)| FileKey {
                print_request_id,
                file_number,
            })
            .collect())
    }

    /// Crea la fila en `print_files`, el archivo vacío en disco con su tamaño final y las
    /// `copies` piezas, en una transacción. Los chunks después se escriben en su lugar.
    pub(crate) fn create_empty_stl_file(
        &self,
        print_request_id: i64,
        file_name: &str,
        total_size: u32,
        copies: u32,
    ) -> Result<FileKey, ApplicationError> {
        self.runtime.block_on(async {
            let mut tx = begin_write(&self.pool).await?;

            let next: Option<(i64,)> = sqlx::query_as(
                "SELECT COALESCE((SELECT MAX(file_number) FROM print_files WHERE print_request_id = $1), 0) + 1 \
                 FROM print_requests WHERE id = $1",
            )
                .bind(print_request_id)
                .fetch_optional(&mut *tx)
                .await?;
            let (file_number,) = next.ok_or_else(|| {
                ApplicationError::NotFound(format!("la solicitud {}", print_request_id))
            })?;
            let key = FileKey {
                print_request_id,
                file_number,
            };
            let model_path = FileStore::model_path(key, file_name);

            sqlx::query(
                "INSERT INTO print_files (print_request_id, file_number, file_name, model_path, size_bytes) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
                .bind(print_request_id)
                .bind(file_number)
                .bind(file_name)
                .bind(&model_path)
                .bind(i64::from(total_size))
                .execute(&mut *tx)
                .await?;

            for _ in 0..copies.max(1) {
                sqlx::query(
                    "INSERT INTO pieces (print_request_id, piece_number, file_number) \
                     VALUES ($1, (SELECT COALESCE(MAX(piece_number), 0) + 1 FROM pieces \
                                  WHERE print_request_id = $1), $2)",
                )
                    .bind(print_request_id)
                    .bind(file_number)
                    .execute(&mut *tx)
                    .await?;
            }

            self.files.create(&model_path, u64::from(total_size))?;
            tx.commit().await?;
            Ok(key)
        })
    }

    /// Escribe `chunk` en `offset` del archivo en disco, sin tocar el resto. No deja
    /// escribir más allá del tamaño que se declaró al crear el archivo.
    pub(crate) fn append_stl_chunk(
        &self,
        key: FileKey,
        offset: u64,
        chunk: &[u8],
    ) -> Result<(), ApplicationError> {
        let row: Option<(String, i64)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT model_path, size_bytes FROM print_files \
                 WHERE print_request_id = $1 AND file_number = $2",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .fetch_optional(&self.pool),
        )?;
        let (model_path, size_bytes) =
            row.ok_or_else(|| ApplicationError::NotFound(format!("el archivo {}", key)))?;
        if offset + chunk.len() as u64 > size_bytes as u64 {
            return Err(ApplicationError::BadRequest(format!(
                "el chunk en {} se pasa del tamaño del archivo {}",
                offset, key
            )));
        }
        Ok(self.files.write_at(&model_path, offset, chunk)?)
    }

    pub(crate) fn get_transfer_download_info(
        &self,
        key: FileKey,
        is_gcode: bool,
    ) -> Result<Option<(String, i64)>, ApplicationError> {
        let row: Option<(String, i64, Option<String>)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT file_name, size_bytes, gcode_path FROM print_files \
                 WHERE print_request_id = $1 AND file_number = $2",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .fetch_optional(&self.pool),
        )?;
        let Some((file_name, size_bytes, gcode_path)) = row else {
            return Ok(None);
        };
        if !is_gcode {
            return Ok(Some((file_name, size_bytes)));
        }
        match gcode_path {
            Some(gcode_path) => {
                let size = i64::try_from(self.files.len(&gcode_path)?).map_err(|_| {
                    ApplicationError::InternalServerError(format!(
                        "el G-code {} es demasiado grande",
                        key
                    ))
                })?;
                Ok(Some((file_name, size)))
            }
            None => Ok(None),
        }
    }

    pub(crate) fn get_transfer_chunk(
        &self,
        key: FileKey,
        is_gcode: bool,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, ApplicationError> {
        let (model_path, gcode_path) = self
            .file_paths(key)?
            .ok_or_else(|| ApplicationError::NotFound(format!("el archivo {}", key)))?;
        let path = if is_gcode {
            gcode_path.ok_or_else(|| {
                ApplicationError::NotFound(format!("el G-code del archivo {}", key))
            })?
        } else {
            model_path
        };
        Ok(self.files.read_at(&path, offset, len)?)
    }
    ///Indicates the state of the file for the slicer
    pub(crate) fn mark_stl_ready(&self, key: FileKey) -> Result<bool, ApplicationError> {
        let result = self.runtime.block_on(
            sqlx::query(
                "UPDATE print_files \
                 SET slicing_status = 'pending', slicing_error = NULL \
                 WHERE print_request_id = $1 AND file_number = $2",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .execute(&self.pool),
        )?;
        Ok(result.rows_affected() > 0)
    }
    #[cfg(test)]
    pub(crate) fn create_print_request(
        &self,
        new_request: &NewPrintRequest,
    ) -> Result<PrintRequest, ApplicationError> {
        let query = format!(
            "INSERT INTO print_requests ({INSERT_COLUMNS}) VALUES ({INSERT_PLACEHOLDERS}) \
             RETURNING {REQUEST_COLUMNS}"
        );
        let row: PrintRequestRow = self.runtime.block_on(
            bind_new_request(sqlx::query_as(AssertSqlSafe(query)), new_request)
                .fetch_one(&self.pool),
        )?;
        row_to_print_request(row)
    }
    #[cfg(test)]
    pub(crate) fn create_print_request_with_files(
        &self,
        new_request: &NewPrintRequest,
        files: &[NewPrintFile],
    ) -> Result<PrintRequestDetail, ApplicationError> {
        let (request_row, file_rows, piece_rows) = self.runtime.block_on(async {
            let mut transaction = begin_write(&self.pool).await?;

            let insert_request = format!(
                "INSERT INTO print_requests ({INSERT_COLUMNS}) VALUES ({INSERT_PLACEHOLDERS}) \
                 RETURNING {REQUEST_COLUMNS}"
            );
            let request_row: PrintRequestRow =
                bind_new_request(sqlx::query_as(AssertSqlSafe(insert_request)), new_request)
                    .fetch_one(&mut *transaction)
                    .await?;
            let request_id = request_row.id;

            let insert_piece = format!(
                "INSERT INTO pieces (print_request_id, piece_number, file_number) \
                 VALUES ($1, $2, $3) RETURNING {PIECE_COLUMNS}"
            );
            let mut file_rows: Vec<StlFileRow> = Vec::with_capacity(files.len());
            let mut piece_rows: Vec<PieceRow> = Vec::new();
            for (index, file) in files.iter().enumerate() {
                let file_number = index as i64 + 1;
                let key = FileKey {
                    print_request_id: request_id,
                    file_number,
                };
                file_rows.push(
                    self.insert_test_file(&mut transaction, key, &file.file_name, &file.bytes)
                        .await?,
                );
                for _ in 0..file.copies {
                    let piece_number = piece_rows.len() as i64 + 1;
                    piece_rows.push(
                        sqlx::query_as(AssertSqlSafe(insert_piece.as_str()))
                            .bind(request_id)
                            .bind(piece_number)
                            .bind(file_number)
                            .fetch_one(&mut *transaction)
                            .await?,
                    );
                }
            }

            let ticket = ticket_code(request_id, &request_row.created_at);
            let subject = format!("Recibimos tu solicitud {}", ticket);
            let body = format!(
                "Hola {}: recibimos tu solicitud de impresión {} ({} archivo/s, {} pieza/s). \
                 Cuando empecemos a imprimirla y cuando esté lista para retirar te vamos a avisar por este medio.",
                new_request.name,
                ticket,
                file_rows.len(),
                piece_rows.len(),
            );
            insert_notification(
                &mut transaction,
                request_id,
                "recibida",
                None,
                &new_request.email,
                &subject,
                &body,
            )
                .await?;

            transaction.commit().await?;
            Ok::<_, ApplicationError>((request_row, file_rows, piece_rows))
        })?;
        Ok((
            row_to_print_request(request_row)?,
            file_rows
                .into_iter()
                .map(row_to_stl_file)
                .collect::<Result<Vec<StlFile>, ApplicationError>>()?,
            piece_rows
                .into_iter()
                .map(row_to_piece)
                .collect::<Result<Vec<Piece>, ApplicationError>>()?,
        ))
    }
    pub(crate) fn count_files(&self, print_request_id: i64) -> Result<i64, ApplicationError> {
        let (count,): (i64,) = self.runtime.block_on(
            sqlx::query_as("SELECT COUNT(*) FROM print_files WHERE print_request_id = $1")
                .bind(print_request_id)
                .fetch_one(&self.pool),
        )?;
        Ok(count)
    }

    pub(crate) fn delete_pieces_for_file(&self, key: FileKey) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("DELETE FROM pieces WHERE print_request_id = $1 AND file_number = $2")
                .bind(key.print_request_id)
                .bind(key.file_number)
                .execute(&self.pool),
        )?;
        Ok(())
    }
}

/// Los parámetros vigentes para el slicer: el ajuste del operador o, si no hay, el del solicitante.
impl Transaction<'_> {
    pub fn insert_request(
        &mut self,
        new_request: &NewPrintRequest,
    ) -> Result<PrintRequest, ApplicationError> {
        let query = format!(
            "INSERT INTO print_requests ({INSERT_COLUMNS}) VALUES ({INSERT_PLACEHOLDERS}) \
             RETURNING {REQUEST_COLUMNS}"
        );
        let row: PrintRequestRow = self.runtime.block_on(
            bind_new_request(sqlx::query_as(AssertSqlSafe(query)), new_request)
                .fetch_one(&mut *self.connection),
        )?;
        row_to_print_request(row)
    }

    /// Guarda el G-code del slicer solo si el archivo sigue con el automático: si mientras
    /// tanto un operador subió el suyo, no se toca. Devuelve si lo guardó.
    pub fn save_auto_gcode(
        &mut self,
        key: FileKey,
        gcode: &Gcode,
    ) -> Result<bool, ApplicationError> {
        let gcode_path = FileStore::gcode_path(key);
        let updated = self.runtime.block_on(
            sqlx::query(
                "UPDATE print_files \
                    SET gcode_path = $1, estimated_minutes = $2, filament_mm = $3, slicing_status = 'done', slicing_error = NULL \
                    WHERE print_request_id = $4 AND file_number = $5 AND gcode_origin = 'auto'",
            )
            .bind(&gcode_path)
            .bind(gcode.estimated_minutes)
            .bind(gcode.filament_mm)
            .bind(key.print_request_id)
            .bind(key.file_number)
            .execute(&mut *self.connection),
        )?;
        let saved = updated.rows_affected() > 0;
        if saved {
            self.files.write(&gcode_path, gcode.text.as_bytes())?;
        }
        Ok(saved)
    }

    pub fn slicing_parameters(
        &mut self,
        print_request_id: i64,
    ) -> Result<Option<SlicingParameters>, ApplicationError> {
        Ok(self
            .runtime
            .block_on(slicing_parameters(&mut self.connection, print_request_id))?)
    }

    pub(crate) fn started_pieces(
        &mut self,
        print_request_id: i64,
    ) -> Result<i64, ApplicationError> {
        let (started,): (i64,) = self.runtime.block_on(
            sqlx::query_as(
                "SELECT COUNT(*) FROM pieces \
                 WHERE print_request_id = $1 AND status IN ('en_ejecucion', 'finalizada')",
            )
            .bind(print_request_id)
            .fetch_one(&mut *self.connection),
        )?;
        Ok(started)
    }

    pub fn set_updated_parameters(
        &mut self,
        print_request_id: i64,
        updated: &UpdatedParameters,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE print_requests SET material_updated = $1, layer_height_updated = $2, \
                    infill_percent_updated = $3, infill_pattern_updated = $4, supports_updated = $5, \
                    orientation_updated = $6, quality_updated = $7 \
                 WHERE id = $8",
            )
            .bind(updated.material.as_deref())
            .bind(updated.layer_height)
            .bind(updated.infill_percent)
            .bind(updated.infill_pattern.as_deref())
            .bind(updated.supports)
            .bind(updated.orientation.as_deref())
            .bind(updated.quality.as_deref())
            .bind(print_request_id)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    /// Los G-code automáticos de la solicitud vuelven a 'pending' (si el servidor se
    /// reinicia, se retoman). Devuelve esos archivos.
    pub fn mark_auto_gcode_pending(
        &mut self,
        print_request_id: i64,
    ) -> Result<Vec<FileKey>, ApplicationError> {
        let files: Vec<(i64,)> = self.runtime.block_on(
            sqlx::query_as(
                "UPDATE print_files SET slicing_status = 'pending', slicing_error = NULL \
                 WHERE print_request_id = $1 AND gcode_origin = 'auto' RETURNING file_number",
            )
            .bind(print_request_id)
            .fetch_all(&mut *self.connection),
        )?;
        Ok(files
            .into_iter()
            .map(|(file_number,)| FileKey {
                print_request_id,
                file_number,
            })
            .collect())
    }
}

async fn slicing_parameters(
    connection: &mut DbConnection,
    print_request_id: i64,
) -> Result<Option<SlicingParameters>, sqlx::Error> {
    let row: Option<SlicingParametersRow> = sqlx::query_as(
        "SELECT COALESCE(layer_height_updated, layer_height), \
                COALESCE(infill_percent_updated, infill_percent), \
                COALESCE(infill_pattern_updated, infill_pattern), \
                COALESCE(supports_updated, supports), \
                COALESCE(quality_updated, quality) \
         FROM print_requests WHERE id = $1",
    )
    .bind(print_request_id)
    .fetch_optional(connection)
    .await?;
    Ok(row.map(
        |(layer_height, infill_percent, infill_pattern, supports, quality)| SlicingParameters {
            layer_height,
            infill_percent,
            infill_pattern,
            supports,
            quality,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{create_test_request, test_database, unknown_parameters};
    use crate::models::status::{PieceStatus, PrintRequestStatus};
    use crate::service::email_service::EmailNotifier;
    use crate::service::{agenda_operations, print_requests_service};
    use crate::slicer::gcode_info::read_gcode;

    #[test]
    fn test_create_and_list_print_requests() {
        let database = test_database();
        let new_request = NewPrintRequest {
            name: "Ana".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            description: "Engranaje".to_string(),
            parameters: unknown_parameters(),
        };

        let created = database.create_print_request(&new_request).unwrap();
        assert_eq!(created.name, "Ana");
        assert!(created.id > 0);

        let list = database.list_print_requests().unwrap();
        assert_eq!(list, vec![created]);
    }

    fn new_request() -> NewPrintRequest {
        NewPrintRequest {
            name: "Ana".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            description: "Avión".to_string(),
            parameters: unknown_parameters(),
        }
    }

    fn new_file(file_name: &str, bytes: &[u8], copies: u32) -> NewPrintFile {
        NewPrintFile {
            file_name: file_name.to_string(),
            bytes: bytes.to_vec(),
            copies,
        }
    }

    fn key(print_request_id: i64, file_number: i64) -> FileKey {
        FileKey {
            print_request_id,
            file_number,
        }
    }

    #[test]
    fn test_create_print_request_with_files_creates_one_piece_per_copy() {
        let database = test_database();
        let files = [
            new_file("fuselaje.stl", b"solid f", 1),
            new_file("ala.stl", b"solid ala", 2),
            new_file("timon.stl", b"solid t", 1),
        ];

        let (request, saved_files, pieces) = database
            .create_print_request_with_files(&new_request(), &files)
            .unwrap();
        assert_eq!(request.status, PrintRequestStatus::Pendiente);

        let numbered: Vec<(i64, &str, i64)> = saved_files
            .iter()
            .map(|file| (file.file_number, file.file_name.as_str(), file.size_bytes))
            .collect();
        assert_eq!(
            numbered,
            vec![
                (1, "fuselaje.stl", 7),
                (2, "ala.stl", 9),
                (3, "timon.stl", 7)
            ]
        );
        assert!(
            saved_files
                .iter()
                .all(|file| file.slicing_status == SlicingStatus::Pending)
        );

        // Las dos alas son dos piezas (2 y 3) que apuntan al mismo archivo.
        let piece_files: Vec<(i64, i64)> = pieces
            .iter()
            .map(|piece| (piece.piece_number, piece.file_number))
            .collect();
        assert_eq!(piece_files, vec![(1, 1), (2, 2), (3, 2), (4, 3)]);
        assert!(
            pieces
                .iter()
                .all(|piece| piece.status == PieceStatus::Pendiente)
        );

        // El STL se guardó una sola vez por archivo, no una vez por pieza.
        let stored: (i64,) = database
            .runtime
            .block_on(sqlx::query_as("SELECT COUNT(*) FROM print_files").fetch_one(&database.pool))
            .unwrap();
        assert_eq!(stored.0, 3);

        assert_eq!(
            database.list_print_requests_with_files().unwrap(),
            vec![(request, saved_files, pieces)]
        );
    }

    #[test]
    fn test_update_print_parameters_keeps_the_requester_values() {
        let database = test_database();
        let (request, _, _) = database
            .create_print_request_with_files(&new_request(), &[new_file("a.stl", b"solid a", 1)])
            .unwrap();

        let first = UpdatedParameters {
            material: Some("PLA".to_string()),
            layer_height: Some(0.16),
            ..UpdatedParameters::default()
        };
        print_requests_service::save_parameters(&database, request.id, &first).unwrap();

        // Un ajuste nuevo pisa al anterior; lo que queda en blanco se borra.
        let second = UpdatedParameters {
            material: Some("ABS".to_string()),
            supports: Some(false),
            ..UpdatedParameters::default()
        };
        print_requests_service::save_parameters(&database, request.id, &second).unwrap();

        let saved = &database.list_print_requests().unwrap()[0];
        assert_eq!(saved.updated_parameters, second);
        assert_eq!(saved.parameters, request.parameters);

        assert!(matches!(
            print_requests_service::save_parameters(&database, 999, &second),
            Err(ApplicationError::NotFound(_))
        ));
    }

    #[test]
    fn test_update_print_parameters_is_locked_once_a_piece_starts() {
        let database = test_database();
        let (request, _, _) = database
            .create_print_request_with_files(&new_request(), &[new_file("a.stl", b"solid a", 2)])
            .unwrap();
        database
            .runtime
            .block_on(
                sqlx::query("UPDATE pieces SET status = 'en_ejecucion' WHERE piece_number = 2")
                    .execute(&database.pool),
            )
            .unwrap();

        assert!(matches!(
            print_requests_service::save_parameters(
                &database,
                request.id,
                &UpdatedParameters::default()
            ),
            Err(ApplicationError::Conflict(_))
        ));
    }

    #[test]
    fn test_update_print_parameters_returns_the_files_to_slice_again() {
        let database = test_database();
        let mut requested = new_request();
        requested.parameters.infill_percent = Some(20);
        requested.parameters.supports = Some(true);
        let (request, files, _) = database
            .create_print_request_with_files(
                &requested,
                &[
                    new_file("a.stl", b"solid a", 1),
                    new_file("b.stl", b"solid b", 1),
                ],
            )
            .unwrap();
        let (auto, operator) = (files[0].key(), files[1].key());
        agenda_operations::save_sliced_gcode(&database, auto, &read_gcode("G1 slicer")).unwrap();
        database
            .runtime
            .block_on(
                sqlx::query(
                    "UPDATE print_files SET slicing_status = 'done', gcode_origin = 'operador' \
                     WHERE print_request_id = $1 AND file_number = $2",
                )
                .bind(operator.print_request_id)
                .bind(operator.file_number)
                .execute(&database.pool),
            )
            .unwrap();

        // Sin ajuste, se lamina con lo que pidió el solicitante.
        let parameters = database
            .get_slicing_parameters(request.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            (parameters.infill_percent, parameters.supports),
            (Some(20), Some(true))
        );
        assert_eq!(database.get_slicing_parameters(999).unwrap(), None);

        // El slicer no usa la orientación ni el material: no hay nada que volver a laminar.
        // Tampoco si el ajuste repite lo que ya pidió el solicitante.
        let not_for_slicer = UpdatedParameters {
            material: Some("PLA".to_string()),
            orientation: Some("acostada".to_string()),
            infill_percent: Some(20),
            ..UpdatedParameters::default()
        };
        assert!(
            print_requests_service::save_parameters(&database, request.id, &not_for_slicer)
                .unwrap()
                .is_empty()
        );
        assert_eq!(slicing_status(&database, auto).0, "done");

        // Cambia el relleno: solo el G-code automático se vuelve a generar, con el ajuste.
        let more_infill = UpdatedParameters {
            infill_percent: Some(40),
            ..UpdatedParameters::default()
        };
        assert_eq!(
            print_requests_service::save_parameters(&database, request.id, &more_infill).unwrap(),
            vec![auto]
        );
        assert_eq!(slicing_status(&database, auto).0, "pending");
        assert_eq!(slicing_status(&database, operator).0, "done");
        assert_eq!(database.pending_stl_keys().unwrap(), vec![auto]);
        let parameters = database
            .get_slicing_parameters(request.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            (parameters.infill_percent, parameters.supports),
            (Some(40), Some(true))
        );

        // Cambiar la configuración rápida también vuelve a laminar el G-code automático.
        let change_preset = UpdatedParameters {
            quality: Some("resistente".to_string()),
            ..UpdatedParameters::default()
        };
        assert_eq!(
            print_requests_service::save_parameters(&database, request.id, &change_preset).unwrap(),
            vec![auto]
        );
        let parameters = database
            .get_slicing_parameters(request.id)
            .unwrap()
            .unwrap();
        assert_eq!(parameters.quality.as_deref(), Some("resistente"));
    }

    #[test]
    fn test_create_print_request_with_files_is_all_or_nothing() {
        let database = test_database();
        // Falla al guardar la segunda pieza: no tiene que quedar ni la solicitud ni los archivos.
        // En PostgreSQL un trigger llama a una función, así que primero se crea la función que falla.
        database
            .runtime
            .block_on(
                sqlx::query(
                    "CREATE FUNCTION fail_for_test() RETURNS trigger LANGUAGE plpgsql \
                     AS $$ BEGIN RAISE EXCEPTION 'falla de prueba'; END $$",
                )
                .execute(&database.pool),
            )
            .unwrap();
        database
            .runtime
            .block_on(
                sqlx::query(
                    "CREATE TRIGGER fail_pieces BEFORE INSERT ON pieces FOR EACH ROW \
                     WHEN (NEW.piece_number = 2) EXECUTE FUNCTION fail_for_test()",
                )
                .execute(&database.pool),
            )
            .unwrap();

        let files = [
            new_file("a.stl", b"solid a", 1),
            new_file("b.stl", b"solid b", 1),
        ];
        assert!(
            database
                .create_print_request_with_files(&new_request(), &files)
                .is_err()
        );
        assert!(database.list_print_requests().unwrap().is_empty());
        assert!(database.pending_stl_keys().unwrap().is_empty());
    }

    #[test]
    fn test_list_keeps_files_and_pieces_with_their_request() {
        let database = test_database();
        let (first, _, _) = database
            .create_print_request_with_files(&new_request(), &[new_file("a.stl", b"solid a", 2)])
            .unwrap();
        let (second, _, _) = database
            .create_print_request_with_files(&new_request(), &[new_file("b.stl", b"solid b", 1)])
            .unwrap();
        let without_files = create_test_request(&database);

        let list = database.list_print_requests_with_files().unwrap();
        let summary: Vec<(i64, usize, usize)> = list
            .iter()
            .map(|(request, files, pieces)| (request.id, files.len(), pieces.len()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (without_files.id, 0, 0),
                (second.id, 1, 1),
                (first.id, 1, 2)
            ]
        );
    }

    #[test]
    fn test_save_stl_numbers_files_per_request() {
        let database = test_database();
        let first = create_test_request(&database);
        let second = create_test_request(&database);

        let one = database
            .save_stl(first.id, "uno.stl", b"solid uno")
            .unwrap();
        let two = database
            .save_stl(first.id, "dos.stl", b"solid dos")
            .unwrap();
        let other = database
            .save_stl(second.id, "otro.stl", b"solid x")
            .unwrap();
        assert_eq!(
            (one.file_number, two.file_number, other.file_number),
            (1, 2, 1)
        );
        assert_eq!(two.print_request_id, first.id);
        assert_eq!(two.size_bytes, 9);
    }

    fn slicing_status(database: &Database, key: FileKey) -> (String, Option<String>) {
        database
            .runtime
            .block_on(
                sqlx::query_as(
                    "SELECT slicing_status, slicing_error FROM print_files \
                     WHERE print_request_id = $1 AND file_number = $2",
                )
                .bind(key.print_request_id)
                .bind(key.file_number)
                .fetch_one(&database.pool),
            )
            .unwrap()
    }

    #[test]
    fn test_slicing_flow() {
        let database = test_database();
        let request = create_test_request(&database);
        let first = database
            .save_stl(request.id, "uno.stl", b"solid uno")
            .unwrap()
            .key();
        let second = database
            .save_stl(request.id, "dos.stl", b"solid dos")
            .unwrap()
            .key();

        assert_eq!(database.pending_stl_keys().unwrap(), vec![first, second]);
        assert_eq!(
            database.get_stl(first).unwrap(),
            Some(b"solid uno".to_vec())
        );
        assert_eq!(database.get_stl(key(request.id, 99)).unwrap(), None);

        agenda_operations::save_sliced_gcode(&database, first, &read_gcode("G1 X10")).unwrap();
        database
            .save_slicing_error(second, "el slicer falló")
            .unwrap();

        assert!(database.pending_stl_keys().unwrap().is_empty());
        assert_eq!(slicing_status(&database, first), ("done".to_string(), None));
        assert_eq!(
            slicing_status(&database, second),
            ("error".to_string(), Some("el slicer falló".to_string()))
        );
    }

    #[test]
    fn test_slicer_does_not_overwrite_operator_gcode() {
        let database = test_database();
        let request = create_test_request(&database);
        let file = database
            .save_stl(request.id, "pieza.stl", b"solid a")
            .unwrap()
            .key();
        agenda_operations::replace_gcode(
            &database,
            file,
            &Gcode {
                estimated_minutes: None,
                ..read_gcode("G1 operador")
            },
        )
        .unwrap();

        agenda_operations::save_sliced_gcode(&database, file, &read_gcode("G1 slicer")).unwrap();
        database.save_slicing_error(file, "falló").unwrap();
        assert_eq!(
            database.get_gcode(file).unwrap(),
            Some("G1 operador".to_string())
        );
    }

    #[test]
    fn test_get_file_and_gcode() {
        let database = test_database();
        let request = create_test_request(&database);

        assert_eq!(database.get_file(key(request.id, 1)).unwrap(), None);

        let saved = database
            .save_stl(request.id, "pieza.stl", b"solid a")
            .unwrap();
        let file = database.get_file(saved.key()).unwrap().unwrap();
        assert_eq!(file, saved);
        assert_eq!(file.slicing_status, SlicingStatus::Pending);
        assert_eq!(database.get_gcode(saved.key()).unwrap(), None);

        agenda_operations::save_sliced_gcode(&database, saved.key(), &read_gcode("G1 X10"))
            .unwrap();
        assert_eq!(
            database.get_gcode(saved.key()).unwrap(),
            Some("G1 X10".to_string())
        );
    }
    #[test]
    fn test_recibida_is_queued_only_after_the_upload_is_confirmed() {
        let database = test_database();
        let created = print_requests_service::create_request(&database, &new_request()).unwrap();

        assert_eq!(created.status, PrintRequestStatus::Pendiente);
        assert!(database.notification_kinds(created.id).unwrap().is_empty());
        let notifier = EmailNotifier::noop();
        print_requests_service::confirm_received(&database, &notifier, created.id).unwrap();
        print_requests_service::confirm_received(&database, &notifier, created.id).unwrap();
        assert_eq!(
            database.notification_kinds(created.id).unwrap(),
            vec!["recibida"]
        );
        let body = &database.list_notifications().unwrap()[0].body;
        assert!(body.contains(&format!("el número de ticket {}", created.ticket())));
        assert!(body.ends_with(":\nhttp://localhost:8080/#estado"), "{body}");
        assert!(matches!(
            print_requests_service::confirm_received(&database, &notifier, 999),
            Err(ApplicationError::NotFound(_))
        ));
        assert_eq!(
            database.list_print_requests_with_files().unwrap(),
            vec![(created, vec![], vec![])]
        );
    }

    #[test]
    fn test_incremental_blob_write_and_chunk_reads() {
        let database = test_database();
        let request = print_requests_service::create_request(&database, &new_request()).unwrap();

        let mut original = vec![0x00; 80];
        original.extend((0..140_000u32).map(|i| (i % 251) as u8));
        let total_size = original.len() as u32;

        let file_key = database
            .create_empty_stl_file(request.id, "pieza.stl", total_size, 2)
            .unwrap();
        assert_eq!(file_key, key(request.id, 1));

        let c0 = &original[..65_536];
        let c1 = &original[65_536..131_072];
        let c2 = &original[131_072..];
        database.append_stl_chunk(file_key, 0, c0).unwrap();
        database.append_stl_chunk(file_key, 65_536, c1).unwrap();
        database.append_stl_chunk(file_key, 131_072, c2).unwrap();

        assert!(
            database
                .append_stl_chunk(file_key, total_size as u64, b"x")
                .is_err()
        );
        assert!(database.append_stl_chunk(key(999_999, 1), 0, b"x").is_err());

        assert!(database.mark_stl_ready(file_key).unwrap());
        assert_eq!(database.get_stl(file_key).unwrap().unwrap(), original);

        let (_, files, pieces) = &database.list_print_requests_with_files().unwrap()[0];
        assert_eq!(files.len(), 1);
        assert_eq!(pieces.len(), 2);

        let (dl_name, dl_size) = database
            .get_transfer_download_info(file_key, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            (dl_name.as_str(), dl_size),
            ("pieza.stl", total_size as i64)
        );
        assert_eq!(
            database
                .get_transfer_chunk(file_key, false, 65_536, c1.len())
                .unwrap(),
            c1
        );

        agenda_operations::save_sliced_gcode(&database, file_key, &read_gcode("G28\nG1 X10\n"))
            .unwrap();
        let (_, g_size) = database
            .get_transfer_download_info(file_key, true)
            .unwrap()
            .unwrap();
        assert_eq!(
            database
                .get_transfer_chunk(file_key, true, 0, g_size as usize)
                .unwrap(),
            b"G28\nG1 X10\n"
        );
    }
    #[test]
    fn test_models_and_gcode_live_on_disk_and_the_database_keeps_their_paths() {
        let database = test_database();
        let request = print_requests_service::create_request(&database, &new_request()).unwrap();
        let file_key = database
            .create_empty_stl_file(request.id, "Avión.STL", 7, 1)
            .unwrap();
        database.append_stl_chunk(file_key, 0, b"solid a").unwrap();
        agenda_operations::save_sliced_gcode(&database, file_key, &read_gcode("G28\n")).unwrap();

        let (model_path, gcode_path): (String, Option<String>) = database
            .runtime
            .block_on(
                sqlx::query_as(
                    "SELECT model_path, gcode_path FROM print_files WHERE print_request_id = $1",
                )
                .bind(request.id)
                .fetch_one(&database.pool),
            )
            .unwrap();
        assert_eq!(model_path, format!("{}/1.stl", request.id));
        assert_eq!(gcode_path, Some(format!("{}/1.gcode", request.id)));
        assert_eq!(
            std::fs::read(database.files.absolute(&model_path)).unwrap(),
            b"solid a"
        );
        assert_eq!(
            database.model_location(file_key).unwrap(),
            Some(database.files.absolute(&model_path))
        );
        assert_eq!(
            std::fs::read(database.files.absolute(&gcode_path.unwrap())).unwrap(),
            b"G28\n"
        );

        let columns: Vec<(String,)> = database
            .runtime
            .block_on(
                sqlx::query_as(
                    "SELECT column_name::text FROM information_schema.columns \
                     WHERE table_schema = current_schema() AND table_name = 'print_files'",
                )
                .fetch_all(&database.pool),
            )
            .unwrap();
        let columns: Vec<&str> = columns.iter().map(|(name,)| name.as_str()).collect();
        assert!(
            !columns.contains(&"stl") && !columns.contains(&"gcode"),
            "{columns:?}"
        );
    }
}
