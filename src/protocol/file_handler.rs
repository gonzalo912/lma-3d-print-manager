use crate::utils::error::ApplicationError;

/// <= 64 KB `[sqn: u16][desc_len: u16][transfer_id: UTF-8][file_bytes]`
#[derive(Debug, PartialEq)]
pub(crate) struct FileHandler {
    pub(crate) sqn: u16,
    pub(crate) transfer_id: String,
    pub(crate) file: Vec<u8>,
}

impl FileHandler {
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let desc = self.transfer_id.as_bytes();
        let desc_len = u16::try_from(desc.len()).expect("transfer_id too long");
        let mut out = Vec::with_capacity(4 + desc.len() + self.file.len());
        out.extend_from_slice(&self.sqn.to_be_bytes());
        out.extend_from_slice(&desc_len.to_be_bytes());
        out.extend_from_slice(desc);
        out.extend_from_slice(&self.file);
        out
    }

    pub(crate) fn from_bytes(data: &[u8]) -> Result<Self, ApplicationError> {
        if data.len() < 4 {
            return Err(ApplicationError::BadRequest(
                "segmento binario muy corto".into(),
            ));
        }
        let sqn = u16::from_be_bytes([data[0], data[1]]);
        let desc_len = u16::from_be_bytes([data[2], data[3]]) as usize;
        if data.len() < 4 + desc_len {
            return Err(ApplicationError::BadRequest("transfer_id truncado".into()));
        }
        let transfer_id = std::str::from_utf8(&data[4..4 + desc_len])
            .map_err(|_| ApplicationError::BadRequest("transfer_id no es UTF-8".into()))?
            .to_string();
        let file = data[4 + desc_len..].to_vec();
        Ok(Self {
            sqn,
            transfer_id,
            file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_handler_binary_roundtrip_and_errors() {
        let h = FileHandler {
            sqn: 3,
            transfer_id: "tx-99".into(),
            file: vec![10, 20, 30, 40],
        };
        let encoded = h.to_bytes();
        assert_eq!(FileHandler::from_bytes(&encoded).unwrap(), h);

        assert!(FileHandler::from_bytes(&[0, 1]).is_err());
        assert!(FileHandler::from_bytes(&[0, 1, 0, 50, b'a']).is_err());
    }
}
