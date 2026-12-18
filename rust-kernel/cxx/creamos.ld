/*
 * CreamOS C++ guest 链接脚本。
 *
 * 要点：
 * 1. 只有一个固定基址——0x0000_7f80_0000_0000，与内核 `cxxldr::IMAGE_BASE`
 *    以及现有 ring3 窗口一致；
 * 2. 权限分离：.text/.rodata/.init_array 走 R+X 段，.data/.bss 走 R+W 段；
 * 3. 因为用 `-mcmodel=large` 编译，clang 会把段名改成 .ltext/.lrodata/
 *    .ldata/.lbss，这里必须一并匹配——否则可写数据会被当成代码放进只读段，
 *    guest 一写全局变量就 #PF；
 * 4. `__init_array_start/end` 显式定义，不依赖 lld 内部默认值（没有
 *    `.init_array` 段时 lld 会把它们定义为 0，PC 相对重定位直接越界）。
 */
OUTPUT_FORMAT("elf64-x86-64")
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

CREAMOS_USER_BASE = 0x7f8000000000;

SECTIONS
{
  . = CREAMOS_USER_BASE;

  .text : {
    *(.text.unlikely .text.unlikely.*)
    *(.text.startup .text.startup.*)
    *(.text .text.*)
    *(.ltext .ltext.*)
  } :text

  .rodata : {
    *(.rodata .rodata.*)
    *(.lrodata .lrodata.*)
  } :text

  .init_array : {
    PROVIDE_HIDDEN(__init_array_start = .);
    KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*) SORT_BY_NAME(.init_array)))
    KEEP(*(SORT_BY_NAME(.linit_array)))
    PROVIDE_HIDDEN(__init_array_end = .);
  } :text

  .fini_array : {
    PROVIDE_HIDDEN(__fini_array_start = .);
    KEEP(*(SORT_BY_NAME(.fini_array)))
    KEEP(*(SORT_BY_NAME(.lfini_array)))
    PROVIDE_HIDDEN(__fini_array_end = .);
  } :text

  . = ALIGN(4096);

  .data : {
    *(.data .data.*)
    *(.ldata .ldata.*)
    *(.got .got.*)
  } :data

  .bss : {
    *(.bss .bss.*)
    *(.lbss .lbss.*)
    *(COMMON)
  } :data

  . = ALIGN(4096);
  __cream_image_end = .;

  /DISCARD/ : {
    *(.comment)
    *(.note*)
    *(.eh_frame .eh_frame_hdr)
    *(.gcc_except_table .gcc_except_table.*)
  }
}

PHDRS
{
  text PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
