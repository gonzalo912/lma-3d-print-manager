use crate::config::max_upload_bytes;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InitialHeader {
    pub(crate) name: String,
    pub(crate) created_at: String,
    pub(crate) total_size: u32,
    pub(crate) session_token: String,
}

impl InitialHeader {
    pub(crate) fn new(
        name: String,
        created_at: String,
        total_size: u32,
        session_token: String,
    ) -> Result<Self, String> {
        if name.trim().is_empty() {
            return Err("name must not be empty".into());
        }
        let limit = max_upload_bytes();
        if total_size == 0 || u64::from(total_size) > limit {
            return Err(format!(
                "total_size {} fuera de rango (1..={})",
                total_size, limit
            ));
        }
        if session_token.trim().is_empty() {
            return Err("session_token must not be empty".into());
        }
        Ok(Self {
            name,
            created_at,
            total_size,
            session_token,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_header_validation() {
        let parsed =
            InitialHeader::new("pieza.stl".into(), "2026".into(), 1024, "tok-1".into()).unwrap();
        assert_eq!(parsed.name, "pieza.stl");
        assert_eq!(parsed.total_size, 1024);
        assert_eq!(parsed.session_token, "tok-1");
        assert!(InitialHeader::new(" ".into(), "".into(), 10, "tok".into()).is_err());
        assert!(InitialHeader::new("a.stl".into(), "".into(), 10, " ".into()).is_err());

        assert!(InitialHeader::new("a.stl".into(), "".into(), 0, "tok".into()).is_err());
        assert!(
            InitialHeader::new(
                "a.stl".into(),
                "".into(),
                (crate::config::DEFAULT_MAX_UPLOAD_BYTES + 1) as u32,
                "tok".into()
            )
            .is_err()
        );
    }
}
