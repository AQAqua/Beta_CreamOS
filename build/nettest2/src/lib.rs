#![no_std]
extern crate alloc;
#[panic_handler]
fn p(_: &core::panic::PanicInfo) -> ! { loop {} }

use core::alloc::{GlobalAlloc, Layout};
pub struct Dummy;
static mut HEAP: [u8; 64 * 1024] = [0; 64 * 1024];
static mut NEXT: usize = 0;
unsafe impl GlobalAlloc for Dummy {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = NEXT;
        let align = l.align().max(1);
        let start = (p + align - 1) & !(align - 1);
        let end = start + l.size();
        if end > HEAP.len() { return core::ptr::null_mut() }
        NEXT = end;
        (core::ptr::addr_of_mut!(HEAP) as *mut u8).add(start)
    }
    unsafe fn dealloc(&self, _p: *mut u8, _l: Layout) {}
}
#[global_allocator]
static A: Dummy = Dummy;

use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rsa::pkcs1v15::VerifyingKey;
use rsa::RsaPublicKey;
use sha2::{Digest, Sha256};

pub fn ecdh(sk: &[u8]) -> [u8; 32] {
    let secret = EphemeralSecret::random(&mut FakeRng { ctr: 7 });
    let pk = secret.public_key();
    let _ep = pk.to_encoded_point(false);
    let mut out = [0u8; 32];
    out[0] = sk.len() as u8;
    out
}

use rsa::rand_core;
pub struct FakeRng { pub ctr: u64 }
impl rand_core::RngCore for FakeRng {
    fn next_u32(&mut self) -> u32 { self.ctr = self.ctr.wrapping_add(1); self.ctr as u32 }
    fn next_u64(&mut self) -> u64 { self.ctr = self.ctr.wrapping_add(1); self.ctr }
    fn fill_bytes(&mut self, dest: &mut [u8]) { for b in dest { *b = self.next_u32() as u8 } }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> { self.fill_bytes(dest); Ok(()) }
}
impl rand_core::CryptoRng for FakeRng {}

pub fn hash(x: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(x);
    h.finalize().into()
}

pub fn verify_rsa(key: &RsaPublicKey, msg: &[u8], sig: &[u8]) -> bool {
    use rsa::signature::Verifier;
    let vk = VerifyingKey::<Sha256>::new(key.clone());
    match rsa::pkcs1v15::Signature::try_from(sig) {
        Ok(s) => vk.verify(msg, &s).is_ok(),
        Err(_) => false,
    }
}

pub fn verify_pss(key: &RsaPublicKey, msg: &[u8], sig: &[u8]) -> bool {
    use rsa::signature::Verifier;
    let vk = rsa::pss::VerifyingKey::<Sha256>::new(key.clone());
    match rsa::pss::Signature::try_from(sig) {
        Ok(s) => vk.verify(msg, &s).is_ok(),
        Err(_) => false,
    }
}

pub fn verify_ecdsa(pk: &p256::PublicKey, msg: &[u8], sig: &p256::ecdsa::Signature) -> bool {
    use p256::ecdsa::signature::Verifier;
    let vk = p256::ecdsa::VerifyingKey::from(pk.clone());
    vk.verify(msg, sig).is_ok()
}

pub fn chacha(key: &[u8; 32], nonce: &[u8; 12], data: &[u8], out: &mut [u8]) {
    use chacha20::cipher::{KeyIvInit, StreamCipher};
    let mut c = chacha20::ChaCha20::new(key.into(), nonce.into());
    let n = data.len().min(out.len());
    out[..n].copy_from_slice(&data[..n]);
    c.apply_keystream(&mut out[..n]);
}

pub fn hmac_sha256(key: &[u8], msg: &[u8], out: &mut [u8; 32]) {
    use hmac::{Hmac, Mac};
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap();
    m.update(msg);
    out.copy_from_slice(&m.finalize().into_bytes());
}

pub fn b64(x: &[u8]) -> alloc::string::String { use base64::Engine; base64::engine::general_purpose::STANDARD.encode(x) }

pub fn parse_pem(x: &[u8]) -> Option<RsaPublicKey> {
    use rsa::pkcs1::DecodeRsaPublicKey;
    RsaPublicKey::from_pkcs1_der(x).ok()
}
pub fn parse_cert(d: &[u8]) -> Option<alloc::string::String> {
    use x509_parser::prelude::*;
    let (_, cert) = X509Certificate::from_der(d).ok()?;
    Some(alloc::string::String::from_utf8_lossy(cert.subject().as_raw()).into_owned())
}
