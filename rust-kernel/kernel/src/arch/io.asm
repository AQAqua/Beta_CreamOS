# src/arch/io.asm (GAS 语法)

.text
.global outb
.global inb
.global outw
.global inw
.global outl
.global inl
.global read_cr3
.global write_cr3
.global read_cr2
.global disable_interrupts
.global enable_interrupts
.global halt
.global read_tsc

# ==========================================
# 1. 基础端口读写 (万能硬件通信驱动)
# ==========================================

# void outb(uint16_t port, uint8_t data)
outb:
    mov dx, di      # 第一个参数 port 放入 dx
    mov al, sil     # 第二个参数 data 放入 al
    out dx, al      # 发送到端口
    ret

# uint8_t inb(uint16_t port)
inb:
    mov dx, di      # 第一个参数 port 放入 dx
    in al, dx       # 从端口读取
    ret

# void outw(uint16_t port, uint16_t data)
outw:
    mov dx, di
    mov ax, si
    out dx, ax
    ret

# uint16_t inw(uint16_t port)
inw:
    mov dx, di
    in ax, dx
    ret

# void outl(uint16_t port, uint32_t data)
outl:
    mov dx, di
    mov eax, esi
    out dx, eax
    ret

# uint32_t inl(uint16_t port)
inl:
    mov dx, di
    in eax, dx
    ret

# ==========================================
# 2. 万能延时驱动 (用于老式硬件同步)
# ==========================================

# void io_wait(void)
# 向 0x80 端口写入 0，这通常只用于产生 1 微秒左右的延迟，防止快速 I/O 导致老式芯片反应不过来
# ==========================================
# 3. 内存与虚拟化核心驱动 (CRx 寄存器)
# ==========================================

# uint64_t read_cr3(void)
# 用于获取当前页表根地址（上下文切换必备）
read_cr3:
    mov rax, cr3
    ret

# void write_cr3(uint64_t cr3_val)
# 用于切换页表（切换进程/地址空间）
write_cr3:
    mov cr3, rdi
    ret

# uint64_t read_cr2(void)
# Page Fault 时，发生错误的虚拟地址会被保存在 CR2 中
read_cr2:
    mov rax, cr2
    ret

# ==========================================
# 4. 核心中断控制 (CPU 控制驱动)
# ==========================================

# void disable_interrupts(void)
# 关中断 (CLI)
disable_interrupts:
    cli
    ret

# void enable_interrupts(void)
# 开中断 (STI)
enable_interrupts:
    sti
    ret

# void halt(void)
# 让 CPU 挂起，直到下一次中断到来。主循环必备，防止 CPU 100% 占用
halt:
    hlt
    ret

# ==========================================
# 5. 高精度时间戳驱动 (RDTSC)
# ==========================================

# uint64_t read_tsc(void)
# 读取 CPU 的时间戳计数器，用于高精度计时或性能测量
read_tsc:
    rdtsc               # 结果存放在 edx:eax
    shl rdx, 32         # 高 32 位左移
    or rax, rdx         # 组合成 64 位
    ret