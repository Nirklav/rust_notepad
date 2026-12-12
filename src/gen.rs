use getrandom::getrandom;
use crate::error::AppError;

pub fn bytes(size: usize) -> Result<Vec<u8>, AppError> {
    let mut entropy = vec![0; size];
    getrandom(&mut entropy)?;
    Ok(entropy)
}
