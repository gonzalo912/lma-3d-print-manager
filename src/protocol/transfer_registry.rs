use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::file_handler::FileHandler;
use super::initial_header::InitialHeader;
use super::transfer_session::{Direction, TransferFile, TransferSession};
use crate::utils::error::ApplicationError;

// Mutex simple: cada operación toca una sola sesión y no hay lecturas dominantes,
// así un RwLock sólo añadiría overhead. El guard se suelta antes de tocar la base.
pub(crate) struct TransferRegistry {
    sessions: Mutex<HashMap<String, TransferSession>>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct TransferStarted {
    pub(crate) transfer_id: String,
    pub(crate) total_segments: u16,
    pub(crate) total_size: u32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct UploadProgress {
    pub(crate) file: TransferFile,
    pub(crate) received_segments: u16,
    pub(crate) total_segments: u16,
    pub(crate) finished: bool,
}

impl Default for TransferRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferRegistry {
    pub(crate) fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Si un hilo paniqueó con el lock tomado, el mapa sigue siendo utilizable: se recupera
    /// el guard en vez de propagar el pánico a todas las transferencias siguientes.
    fn lock_sessions(&self) -> MutexGuard<'_, HashMap<String, TransferSession>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn start(
        &self,
        direction: Direction,
        file: TransferFile,
        header: &InitialHeader,
    ) -> TransferStarted {
        let transfer_id = Uuid::new_v4().to_string();
        let session = TransferSession::new(direction, file, header);
        let started = TransferStarted {
            transfer_id: transfer_id.clone(),
            total_segments: session.total_segments,
            total_size: session.total_size,
        };
        self.lock_sessions().insert(transfer_id, session);
        started
    }

    pub(crate) fn receive_segment<F>(
        &self,
        segment: &FileHandler,
        session_token: &str,
        write_chunk: F,
    ) -> Result<UploadProgress, ApplicationError>
    where
        F: FnOnce(TransferFile, u64, &[u8]) -> Result<(), ApplicationError>,
    {
        let (file, offset, finished, total_segments) = {
            let sessions = self.lock_sessions();
            let s = sessions
                .get(&segment.transfer_id)
                .ok_or_else(|| ApplicationError::NotFound("Invalid Transference ID".into()))?;

            if s.direction != Direction::Upload {
                return Err(ApplicationError::BadRequest(
                    "Attempt to upload in a download session".into(),
                ));
            }
            if s.session_token != session_token {
                return Err(ApplicationError::Forbidden("Invalid session token".into()));
            }
            if segment.sqn != s.next_sqn {
                return Err(ApplicationError::BadRequest(format!(
                    "Unordered segment: expected {}, got {}",
                    s.next_sqn, segment.sqn
                )));
            }
            let (offset, expected_len) = s.range_for(segment.sqn);
            if segment.file.len() != expected_len {
                return Err(ApplicationError::BadRequest(format!(
                    "segment {} length {} B, expected {} B",
                    segment.sqn,
                    segment.file.len(),
                    expected_len
                )));
            }
            let finished = segment.sqn + 1 >= s.total_segments;
            (s.file, offset, finished, s.total_segments)
        };

        write_chunk(file, offset, &segment.file)?;

        let mut sessions = self.lock_sessions();
        if finished {
            sessions.remove(&segment.transfer_id);
        } else if let Some(s) = sessions.get_mut(&segment.transfer_id) {
            s.next_sqn += 1;
            s.last_seen = Instant::now();
        }

        Ok(UploadProgress {
            file,
            received_segments: segment.sqn + 1,
            total_segments,
            finished,
        })
    }

    pub(crate) fn next_segment<F>(
        &self,
        transfer_id: &str,
        session_token: &str,
        read_chunk: F,
    ) -> Result<FileHandler, ApplicationError>
    where
        F: FnOnce(TransferFile, u64, usize) -> Result<Vec<u8>, ApplicationError>,
    {
        let (file, sqn, offset, len, finished) = {
            let sessions = self.lock_sessions();
            let s = sessions
                .get(transfer_id)
                .ok_or_else(|| ApplicationError::NotFound("Invalid Transference ID".into()))?;

            if s.direction != Direction::Download {
                return Err(ApplicationError::BadRequest(
                    "Attempt to download in an upload session".into(),
                ));
            }
            if s.session_token != session_token {
                return Err(ApplicationError::Forbidden("Invalid session token".into()));
            }

            let sqn = s.next_sqn;
            let (offset, len) = s.range_for(sqn);
            let finished = sqn + 1 >= s.total_segments;
            (s.file, sqn, offset, len, finished)
        };

        let chunk = read_chunk(file, offset, len)?;
        if chunk.len() != len {
            return Err(ApplicationError::InternalServerError(format!(
                "se leyeron {} B, se esperaban {} B",
                chunk.len(),
                len
            )));
        }

        let mut sessions = self.lock_sessions();
        if finished {
            sessions.remove(transfer_id);
        } else if let Some(s) = sessions.get_mut(transfer_id) {
            s.next_sqn += 1;
            s.last_seen = Instant::now();
        }

        Ok(FileHandler {
            sqn,
            transfer_id: transfer_id.to_string(),
            file: chunk,
        })
    }

    /// Removes the sessions closed due to errores/disconections if max_idle seconds happened
    /// since its last call
    pub(crate) fn reap_dead(&self, max_idle: Duration) {
        let now = Instant::now();
        self.lock_sessions()
            .retain(|_, s| now.duration_since(s.last_seen) < max_idle);
    }
}

#[cfg(test)]
mod tests {
    use super::super::transfer_session::FILE_SEGMENT_BYTES;
    use super::*;

    fn header(name: &str, total_size: usize, token: &str) -> InitialHeader {
        InitialHeader::new(name.into(), "2026".into(), total_size as u32, token.into()).unwrap()
    }

    fn segment(sqn: u16, transfer_id: &str, file: Vec<u8>) -> FileHandler {
        FileHandler {
            sqn,
            transfer_id: transfer_id.to_string(),
            file,
        }
    }

    fn status(error: ApplicationError) -> &'static str {
        match error {
            ApplicationError::BadRequest(_) => "bad_request",
            ApplicationError::NotFound(_) => "not_found",
            ApplicationError::Forbidden(_) => "forbidden",
            ApplicationError::InternalServerError(_) => "internal",
            _ => "other",
        }
    }

    fn file(number: i64) -> TransferFile {
        TransferFile::model(crate::models::print_file::FileKey {
            print_request_id: 1,
            file_number: number,
        })
    }

    #[test]
    fn upload_full_flow_writes_chunks_at_exact_offsets() {
        let reg = TransferRegistry::new();
        let total_size = FILE_SEGMENT_BYTES + 50;
        let started = reg.start(
            Direction::Upload,
            file(42),
            &header("modelo.stl", total_size, "tok-user"),
        );
        assert_eq!(started.total_segments, 2);
        assert_eq!(started.total_size, total_size as u32);

        let mut stored = vec![0u8; total_size];
        let first = reg
            .receive_segment(
                &segment(0, &started.transfer_id, vec![0xAA; FILE_SEGMENT_BYTES]),
                "tok-user",
                |id, off, data| {
                    assert_eq!((id, off), (file(42), 0));
                    stored[..data.len()].copy_from_slice(data);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(
            first,
            UploadProgress {
                file: file(42),
                received_segments: 1,
                total_segments: 2,
                finished: false
            }
        );

        let last = reg
            .receive_segment(
                &segment(1, &started.transfer_id, vec![0xBB; 50]),
                "tok-user",
                |id, off, data| {
                    assert_eq!((id, off), (file(42), FILE_SEGMENT_BYTES as u64));
                    stored[off as usize..].copy_from_slice(data);
                    Ok(())
                },
            )
            .unwrap();
        assert!(last.finished);
        assert_eq!(
            &stored[..FILE_SEGMENT_BYTES],
            &vec![0xAA; FILE_SEGMENT_BYTES][..]
        );
        assert_eq!(&stored[FILE_SEGMENT_BYTES..], &vec![0xBB; 50][..]);

        let again = reg.receive_segment(
            &segment(1, &started.transfer_id, vec![0xBB; 50]),
            "tok-user",
            |_, _, _| Ok(()),
        );
        assert_eq!(status(again.unwrap_err()), "not_found");
    }

    #[test]
    fn upload_validation_errors() {
        let reg = TransferRegistry::new();
        let started = reg.start(
            Direction::Upload,
            file(1),
            &header("test.stl", FILE_SEGMENT_BYTES + 10, "owner-tok"),
        );
        let id = started.transfer_id;

        let other_token = reg.receive_segment(
            &segment(0, &id, vec![1; FILE_SEGMENT_BYTES]),
            "otro-tok",
            |_, _, _| Ok(()),
        );
        assert_eq!(status(other_token.unwrap_err()), "forbidden");

        let out_of_order =
            reg.receive_segment(&segment(1, &id, vec![1; 10]), "owner-tok", |_, _, _| Ok(()));
        assert_eq!(status(out_of_order.unwrap_err()), "bad_request");

        let bad_len = reg.receive_segment(
            &segment(0, &id, vec![1; 123]),
            "owner-tok",
            |_, _, _| Ok(()),
        );
        assert_eq!(status(bad_len.unwrap_err()), "bad_request");
    }

    #[test]
    fn download_full_flow_reads_slices_in_order() {
        let reg = TransferRegistry::new();
        let original: Vec<u8> = (0..FILE_SEGMENT_BYTES + 25)
            .map(|i| (i % 251) as u8)
            .collect();
        let started = reg.start(
            Direction::Download,
            file(99),
            &header("pieza.gcode", original.len(), "admin-tok"),
        );

        let first = reg
            .next_segment(&started.transfer_id, "admin-tok", |db_id, off, len| {
                assert_eq!((db_id, off, len), (file(99), 0, FILE_SEGMENT_BYTES));
                Ok(original[off as usize..off as usize + len].to_vec())
            })
            .unwrap();
        assert_eq!(first.sqn, 0);
        assert_eq!(first.transfer_id, started.transfer_id);
        assert_eq!(first.file, original[..FILE_SEGMENT_BYTES]);

        let second = reg
            .next_segment(&started.transfer_id, "admin-tok", |db_id, off, len| {
                assert_eq!((db_id, off, len), (file(99), FILE_SEGMENT_BYTES as u64, 25));
                Ok(original[off as usize..off as usize + len].to_vec())
            })
            .unwrap();
        assert_eq!(second.sqn, 1);
        assert_eq!(second.file, original[FILE_SEGMENT_BYTES..]);

        let after_end = reg.next_segment(&started.transfer_id, "admin-tok", |_, _, _| Ok(vec![]));
        assert_eq!(status(after_end.unwrap_err()), "not_found");
    }

    #[test]
    fn download_errors_and_reap_dead() {
        let reg = TransferRegistry::new();
        let started = reg.start(Direction::Download, file(7), &header("x.stl", 100, "tok-a"));
        let id = started.transfer_id;

        let other_token = reg.next_segment(&id, "tok-b", |_, _, _| Ok(vec![0; 100]));
        assert_eq!(status(other_token.unwrap_err()), "forbidden");

        let short_read = reg.next_segment(&id, "tok-a", |_, _, _| Ok(vec![0; 10]));
        assert_eq!(status(short_read.unwrap_err()), "internal");

        reg.reap_dead(Duration::from_secs(0));
        let reaped = reg.next_segment(&id, "tok-a", |_, _, _| Ok(vec![0; 100]));
        assert_eq!(status(reaped.unwrap_err()), "not_found");
    }
}
