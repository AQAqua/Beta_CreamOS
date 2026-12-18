/* CreamOS 用户态程序链接脚本
 *
 * 地址常量与内核 rust-kernel/kernel/src/proc.rs 保持一致：
 *   CODE_VA  = 0x0000_7f80_0000_0000   （代码页，只读可执行）
 *   DATA_VA  = CODE_VA + 0x1000        （数据页，可写不可执行）
 *   STACK_VA = CODE_VA + 0x2000        （栈页）
 *
 * 约束（当前内核每进程只映射这 3 页）：
 *   * 镜像 = .text + .rodata + .init_array + .fini_array + .data + .got，须 < 4 KiB；
 *   * .bss 落在 DATA_VA，也须 < 4 KiB。
 * 违反约束时下面的 ASSERT 会在链接期直接报错，而不是运行期缺页崩溃。
 *
 * 注意：-mcmodel=large 会把代码/只读数据分别放进 .ltext/.lrodata/.ldata/.lbss，
 * 所以这些段都必须显式收进对应的输出段，不能靠链接器兜底放置。
 */
ENTRY(_start)

SECTIONS
{
    . = 0x00007f8000000000;

    /* 入口必须落在镜像偏移 0（内核把镜像首字节直接放到 CODE_VA 后跳过去）。 */
    .text : {
        *(.text.entry)
        *(.text .text.*)
        *(.ltext .ltext.*)
    }

    .rodata : {
        *(.rodata .rodata.*)
        *(.lrodata .lrodata.*)
    }

    .init_array : {
        . = ALIGN(8);
        __init_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*)))
        KEEP(*(.init_array))
        __init_array_end = .;
    }

    .fini_array : {
        . = ALIGN(8);
        __fini_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.fini_array.*)))
        KEEP(*(.fini_array))
        __fini_array_end = .;
    }

    .data : {
        *(.data .data.*)
        *(.ldata .ldata.*)
        *(.got .got.plt)
    }

    /* 镜像尾：.data 结束后对齐到 4 KiB 边界之前都算镜像大小。 */
    __image_end = .;

    /* .bss 固定在内核提供的数据页。 */
    . = 0x00007f8000001000;
    .bss (NOLOAD) : {
        . = ALIGN(8);
        __bss_start = .;
        *(.bss .bss.*)
        *(.lbss .lbss.*)
        *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    }

    /DISCARD/ : {
        *(.eh_frame .eh_frame_hdr)
        *(.note .note.*)
        *(.comment)
        *(.gcc_except_table*)
        *(.llvm_addrsig)
    }
}

/* 镜像（不含 .bss）必须装进一张 4 KiB 代码页。 */
ASSERT(__image_end - 0x00007f8000000000 <= 4096, "CreamOS: user image exceeds 4 KiB code page")
/* .bss 必须装进一张 4 KiB 数据页。 */
ASSERT(__bss_end - 0x00007f8000001000 <= 4096, "CreamOS: .bss exceeds 4 KiB data page (use tiny-arena)")
