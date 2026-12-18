// src/arch/mod.rs
use core::arch::global_asm;

// 引入刚才写的汇编文件
global_asm!(include_str!("io.asm"));

// 声明外部汇编函数
extern "C" {
    pub fn outb(port: u16, data: u8);
    pub fn inb(port: u16) -> u8;
    pub fn outw(port: u16, data: u16);
    pub fn inw(port: u16) -> u16;
    pub fn outl(port: u16, data: u32);
    pub fn inl(port: u16) -> u32;


    

    pub fn read_cr3() -> u64;
    fn write_cr3(cr3_val: u64);
    fn read_cr2() -> u64;

    fn disable_interrupts();
    fn enable_interrupts();
    fn halt();

    fn read_tsc() -> u64;
}

/// 安全封装的端口操作结构体
pub struct Port<T> {
    port: u16,
    _phantom: core::marker::PhantomData<T>,
}

impl<T> Port<T> {
    pub const fn new(port: u16) -> Self {
        Self { port, _phantom: core::marker::PhantomData }
    }
}

pub struct PortReadOnly<T> { port: u16, _phantom: core::marker::PhantomData<T> }
pub struct PortWriteOnly<T> { port: u16, _phantom: core::marker::PhantomData<T> }

impl PortReadOnly<u8> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }
impl PortReadOnly<u16> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }
impl PortReadOnly<u32> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }

impl PortWriteOnly<u8> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }
impl PortWriteOnly<u16> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }
impl PortWriteOnly<u32> { pub const fn new(port: u16) -> Self { Self { port, _phantom: core::marker::PhantomData } } }

// 实现 Read/Write Traits
pub trait PortRead { unsafe fn read(&self) -> Self::Type; type Type; }
pub trait PortWrite { unsafe fn write(&mut self, value: Self::Type); type Type; }

impl PortRead for PortReadOnly<u8> { type Type = u8; unsafe fn read(&self) -> u8 { inb(self.port) } }
impl PortRead for PortReadOnly<u16> { type Type = u16; unsafe fn read(&self) -> u16 { inw(self.port) } }
impl PortRead for PortReadOnly<u32> { type Type = u32; unsafe fn read(&self) -> u32 { inl(self.port) } }

impl PortWrite for PortWriteOnly<u8> { type Type = u8; unsafe fn write(&mut self, value: u8) { outb(self.port, value) } }
impl PortWrite for PortWriteOnly<u16> { type Type = u16; unsafe fn write(&mut self, value: u16) { outw(self.port, value) } }
impl PortWrite for PortWriteOnly<u32> { type Type = u32; unsafe fn write(&mut self, value: u32) { outl(self.port, value) } }

// 辅助函数封装
pub unsafe fn cpu_halt() { halt(); }
pub unsafe fn cli() { disable_interrupts(); }
pub unsafe fn sti() { enable_interrupts(); }
pub unsafe fn io_delay() { core::arch::asm!("out 0x80, al", in("al") 0u8, options(nomem, nostack, preserves_flags)); }
pub fn rdtsc() -> u64 { unsafe { read_tsc() } }

// 页表寄存器操作
pub unsafe fn get_current_page_table() -> u64 { read_cr3() }
pub unsafe fn switch_page_table(cr3: u64) { write_cr3(cr3); }
pub unsafe fn get_fault_address() -> u64 { read_cr2() }