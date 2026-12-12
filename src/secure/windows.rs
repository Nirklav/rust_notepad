use std::ptr;
use zeroize::Zeroize;
use crate::{AppError, gen};
use crate::secure::CryptBackend;

#[cfg(windows)]
use winapi::um::wincrypt::DATA_BLOB;

const ENTROPY_SIZE : usize = 64;

#[derive(Debug)]
pub struct WindowsCryptBackend;

#[cfg(windows)]
impl CryptBackend for WindowsCryptBackend {
    fn crypt(data: &mut [u8]) -> Result<Vec<u8>, AppError> {
        let mut entropy_bytes = gen::bytes(ENTROPY_SIZE)?;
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
                0,
                &mut out_blob as *mut _
            ) != 0
        };

        if success {
            let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as _) };
            let mut result = Vec::with_capacity(entropy_bytes.len() + slice.len());
            result.extend_from_slice(&entropy_bytes);
            result.extend_from_slice(slice);

            unsafe {
                winapi::um::winbase::LocalFree(out_blob.pbData as _);
            }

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
                0,
                &mut out_blob as *mut _
            ) != 0
        };

        if success {
            let slice = if out_blob.cbData == 0 {
                &mut []
            } else {
                unsafe { std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as _) }
            };
            let result = slice.to_vec();
            slice.zeroize();

            unsafe {
                winapi::um::winbase::LocalFree(out_blob.pbData as _);
                winapi::um::winbase::LocalFree(out_desc as _);
            }

            Ok(result)
        } else {
            Err(AppError::internal("Error on encrypt"))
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
}
