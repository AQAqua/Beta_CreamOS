#![no_std]
#[panic_handler]
fn p(_: &core::panic::PanicInfo) -> ! { loop {} }
#[no_mangle]
pub fn limbs(a: [u64;3], b: u64) -> [u64;4] {
    let mut r = [0u64;4];
    let mut carry = 0u64;
    for i in 0..3 {
        let t = (a[i] as u128) * (b as u128) + carry as u128 + r[i] as u128;
        r[i] = t as u64;
        carry = (t >> 64) as u64;
    }
    r[3] = carry;
    r
}
#[no_mangle]
pub fn widen(x: u32) -> u64 { let a = x as u64; a.wrapping_mul(0x100000001) >> 32 }
