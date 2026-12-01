//! Storage failures that can be reported without access to the server's files.
use serde::{Deserialize, Serialize};
use std::{error::Error, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageFault {
    Full,
    Quota,
}

impl StorageFault {
    /// Use at filesystem boundaries. Other resources can also return ENOSPC.
    pub fn from_error(mut error: &(dyn Error + 'static)) -> Option<Self> {
        loop {
            if let Some(e) = error.downcast_ref::<io::Error>() {
                return match e.kind() {
                    io::ErrorKind::StorageFull => Some(Self::Full),
                    io::ErrorKind::QuotaExceeded => Some(Self::Quota),
                    _ => None,
                };
            }
            error = error.source()?;
        }
    }

    pub fn exit_code(self) -> u8 {
        match self {
            Self::Full => 73,
            Self::Quota => 74,
        }
    }

    pub fn from_exit(code: Option<i32>) -> Option<Self> {
        match code {
            Some(73) => Some(Self::Full),
            Some(74) => Some(Self::Quota),
            _ => None,
        }
    }

    pub fn io_error(self) -> io::Error {
        match self {
            Self::Full => io::ErrorKind::StorageFull,
            Self::Quota => io::ErrorKind::QuotaExceeded,
        }
        .into()
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageStatus {
    pub recovery: Option<StorageFault>,
    pub layout: Option<StorageFault>,
    pub checkpoint: Option<StorageFault>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filesystem_errors_survive_child_exit_without_a_log_file() {
        for fault in [StorageFault::Full, StorageFault::Quota] {
            assert_eq!(StorageFault::from_error(&fault.io_error()), Some(fault));
            assert_eq!(
                StorageFault::from_exit(Some(i32::from(fault.exit_code()))),
                Some(fault)
            );
        }
        assert_eq!(
            StorageFault::from_error(&io::Error::from(io::ErrorKind::PermissionDenied)),
            None
        );
        assert_eq!(StorageFault::from_exit(Some(1)), None);
        assert_eq!(StorageFault::from_exit(None), None);
    }
}
