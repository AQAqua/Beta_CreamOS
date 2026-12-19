#![no_std]
#[panic_handler]
fn p(_: &core::panic::PanicInfo)->!{loop{}}
pub fn f() { let _ = core::mem::size_of::<polyval::Polyval>(); }
