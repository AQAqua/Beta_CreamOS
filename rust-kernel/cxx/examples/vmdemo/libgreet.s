# libgreet.so — 最小共享库。
#
# 刻意包含三类需要在装载时处理的重定位：
#   * .data 里指向 .rodata 的 64 位指针（R_X86_64_64）；
#   * 对未定义符号 cream_write 的 PLT 调用（R_X86_64_JUMP_SLOT）；
#   * 全局变量 lib_counter（.data，装载后可读写）。

    .section .rodata
.Lmessage:
    .asciz "hello from libgreet"

    .data
    .p2align 3
    .globl lib_pointer
lib_pointer:
    .quad .Lmessage

    .globl lib_counter
lib_counter:
    .quad 42

    .text
    .globl lib_add
    .type lib_add,@function
lib_add:
    lea (%rdi,%rsi), %rax
    ret

    .globl lib_message
    .type lib_message,@function
lib_message:
    lea .Lmessage(%rip), %rax
    ret

    .globl lib_emit
    .type lib_emit,@function
lib_emit:
    sub $8, %rsp
    mov $1, %edi
    lea .Lmessage(%rip), %rsi
    mov $20, %edx
    call cream_write@PLT
    add $8, %rsp
    ret
