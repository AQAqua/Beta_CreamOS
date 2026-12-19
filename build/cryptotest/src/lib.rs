#![no_std]
#[panic_handler]
fn p(_: &core::panic::PanicInfo) -> ! { loop {} }
pub fn h(x: &[u8]) -> [u8; 32] { use sha2_old::Digest; let mut d = sha2_old::Sha256::new(); d.update(x); d.finalize().into() }
pub fn c(k: &[u8;32], n: &[u8;12], a: &[u8], p: &[u8], out: &mut [u8]) { use chacha20poly1305::{aead::{AeadInPlace, KeyInit}, ChaCha20Poly1305, Nonce}; let c = ChaCha20Poly1305::new(k.into()); let mut b = heapless_free(p); let _ = c.encrypt_in_place(&Nonce::from(*n), a, &mut b); out[..b.len()].copy_from_slice(&b); }
fn heapless_free(p: &[u8]) -> alloc::vec::Vec<u8> { p.to_vec() }
extern crate alloc;
