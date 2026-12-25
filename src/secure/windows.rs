use std::ptr;
use zeroize::{Zeroize, Zeroizing};
use crate::{AppError, gen};
use crate::secure::CryptBackend;

#[cfg(windows)]
use winapi::um::dpapi::CRYPTPROTECT_UI_FORBIDDEN;
#[cfg(windows)]
use winapi::um::wincrypt::DATA_BLOB;

const ENTROPY_SIZE : usize = 64;

#[cfg(windows)]
struct LocalFreeGuard(*mut winapi::ctypes::c_void);

#[cfg(windows)]
impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                winapi::um::winbase::LocalFree(self.0);
            }
        }
    }
}

#[derive(Debug)]
pub struct WindowsCryptBackend;

#[cfg(windows)]
impl CryptBackend for WindowsCryptBackend {
    fn crypt(data: &mut [u8]) -> Result<Vec<u8>, AppError> {
        let mut entropy_bytes = Zeroizing::new(gen::bytes(ENTROPY_SIZE)?);
        let mut entropy_blob = DATA_BLOB {
            pbData: entropy_bytes.as_mut_ptr(),
            cbData: entropy_bytes.len() as _
        };
        let mut in_blob = DATA_BLOB {
            pbData: data.as_mut_ptr(),
            cbData: data.len() as _
        };

        let mut out_blob = DATA_BLOB::default();
        let success = unsafe {
            winapi::um::dpapi::CryptProtectData(
                &mut in_blob as *mut _,
                ptr::null(),
                &mut entropy_blob as *mut _,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob as *mut _
            ) != 0
        };

        if success {
            let _out_guard = LocalFreeGuard(out_blob.pbData as _);
            if out_blob.cbData > 0 && out_blob.pbData.is_null() {
                return Err(AppError::internal("Error on encrypt"));
            }
            let slice = if out_blob.cbData == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as _) }
            };
            let mut result = Vec::with_capacity(entropy_bytes.len() + slice.len());
            result.extend_from_slice(&entropy_bytes);
            result.extend_from_slice(slice);

            Ok(result)
        } else {
            Err(AppError::internal("Error on encrypt"))
        }
    }

    fn decrypt(data: &mut [u8]) -> Result<Vec<u8>, AppError> {
        if data.len() <= ENTROPY_SIZE {
            return Err(AppError::internal("Invalid encrypted credentials"));
        }
        let (entropy_bytes, data_bytes) = data.split_at_mut(ENTROPY_SIZE);
        let mut entropy_blob = DATA_BLOB {
            pbData: entropy_bytes.as_mut_ptr(),
            cbData: entropy_bytes.len() as _
        };
        let mut in_blob = DATA_BLOB {
            pbData: data_bytes.as_mut_ptr(),
            cbData: data_bytes.len() as _
        };

        let mut out_blob = DATA_BLOB::default();
        let mut out_desc = ptr::null_mut();
        let success = unsafe {
            winapi::um::dpapi::CryptUnprotectData(
                &mut in_blob as *mut _,
                &mut out_desc as *mut _,
                &mut entropy_blob as *mut _,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob as *mut _
            ) != 0
        };

        if success {
            let _desc_guard = LocalFreeGuard(out_desc as _);
            let _out_guard = LocalFreeGuard(out_blob.pbData as _);
            if out_blob.cbData > 0 && out_blob.pbData.is_null() {
                return Err(AppError::internal("Error on decrypt"));
            }
            let slice = if out_blob.cbData == 0 {
                &mut []
            } else {
                unsafe { std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as _) }
            };
            let result = slice.to_vec();
            slice.zeroize();

            Ok(result)
        } else {
            Err(AppError::internal("Error on decrypt"))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn rejects_credential_blobs_with_no_encrypted_payload() {
        let mut bytes = [0; ENTROPY_SIZE];
        for len in [0, ENTROPY_SIZE - 1, ENTROPY_SIZE] {
            assert!(matches!(
                WindowsCryptBackend::decrypt(&mut bytes[..len]),
                Err(AppError::Internal("Invalid encrypted credentials"))
            ));
        }
    }

    #[test]
    fn round_trips_and_reports_decrypt_error_on_corrupted_blob() {
        let mut plaintext = b"secret oauth payload".to_vec();
        let mut encrypted = WindowsCryptBackend::crypt(&mut plaintext).unwrap();
        let decrypted = WindowsCryptBackend::decrypt(&mut encrypted).unwrap();
        assert_eq!(decrypted, b"secret oauth payload");

        let mut corrupted = vec![0u8; ENTROPY_SIZE + 16];
        assert!(matches!(
            WindowsCryptBackend::decrypt(&mut corrupted),
            Err(AppError::Internal("Error on decrypt"))
        ));
    }
}
