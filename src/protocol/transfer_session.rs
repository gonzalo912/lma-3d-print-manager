use std::time::Instant;

use super::initial_header::InitialHeader;
use crate::models::print_file::FileKey;

pub(crate) const FILE_SEGMENT_BYTES: usize = 64 * 1024; // 64 KB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Upload,
    Download,
}

/// Qué archivo mueve una transferencia: el modelo o su G-code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransferFile {
    pub(crate) key: FileKey,
    pub(crate) is_gcode: bool,
}

impl TransferFile {
    pub(crate) fn model(key: FileKey) -> Self {
        Self {
            key,
            is_gcode: false,
        }
    }
}

pub(super) struct TransferSession {
    pub(super) direction: Direction,
    pub(super) file: TransferFile,
    pub(super) session_token: String,
    pub(super) total_size: u32,
    pub(super) total_segments: u16,
    pub(super) next_sqn: u16,
    pub(super) last_seen: Instant,
}

impl TransferSession {
    pub(super) fn new(direction: Direction, file: TransferFile, header: &InitialHeader) -> Self {
        let total_segments =
            u64::from(header.total_size).div_ceil(FILE_SEGMENT_BYTES as u64) as u16;
        Self {
            direction,
            file,
            session_token: header.session_token.clone(),
            total_size: header.total_size,
            total_segments,
            next_sqn: 0,
            last_seen: Instant::now(),
        }
    }

    pub(super) fn range_for(&self, sqn: u16) -> (u64, usize) {
        let offset = (sqn as u64) * (FILE_SEGMENT_BYTES as u64);
        let len = (self.total_size as u64)
            .saturating_sub(offset)
            .min(FILE_SEGMENT_BYTES as u64) as usize;
        (offset, len)
    }
}
