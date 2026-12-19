#![no_std]
pub fn f(x: &[u8]) -> [u8;32] { use sha2::Digest; let mut h = sha2::Sha256::new(); h.update(x); h.finalize().into() }
