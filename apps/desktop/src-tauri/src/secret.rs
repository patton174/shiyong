#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::w,
};

#[cfg(windows)]
pub fn protect(secret: &str) -> Result<Vec<u8>, SecretError> {
    if secret.is_empty() {
        return Err(SecretError::Empty);
    }
    let length = u32::try_from(secret.len()).map_err(|_| SecretError::TooLarge)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: secret.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &input,
            w!("Shiyong AI credential"),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|_| SecretError::Protect)?;
    }

    copy_and_free(output).ok_or(SecretError::Protect)
}

#[cfg(windows)]
pub fn unprotect(protected: &[u8]) -> Result<String, SecretError> {
    if protected.is_empty() {
        return Err(SecretError::Empty);
    }
    let length = u32::try_from(protected.len()).map_err(|_| SecretError::TooLarge)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: protected.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|_| SecretError::Unprotect)?;
    }

    let bytes = copy_and_free(output).ok_or(SecretError::Unprotect)?;
    String::from_utf8(bytes).map_err(|_| SecretError::InvalidEncoding)
}

#[cfg(windows)]
fn copy_and_free(blob: CRYPT_INTEGER_BLOB) -> Option<Vec<u8>> {
    if blob.pbData.is_null() {
        return (blob.cbData == 0).then(Vec::new);
    }

    let bytes = unsafe {
        std::slice::from_raw_parts(blob.pbData.cast_const(), blob.cbData as usize).to_vec()
    };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
    }
    Some(bytes)
}

#[cfg(not(windows))]
pub fn protect(_secret: &str) -> Result<Vec<u8>, SecretError> {
    Err(SecretError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn unprotect(_protected: &[u8]) -> Result<String, SecretError> {
    Err(SecretError::UnsupportedPlatform)
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("credential must not be empty")]
    Empty,
    #[error("credential is too large")]
    TooLarge,
    #[error("credential protection failed")]
    Protect,
    #[error("credential decryption failed")]
    Unprotect,
    #[error("decrypted credential is not valid UTF-8")]
    InvalidEncoding,
    #[cfg(not(windows))]
    #[error("secure credential storage is unavailable on this platform")]
    UnsupportedPlatform,
}
