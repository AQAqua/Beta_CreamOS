// 演示程序共用的输出助手。
//
// 直接用 `cream_write` 写 fd 1（已确认可用的系统调用通路），避免依赖 printf
// 的格式化实现——本轮验证目标是内核的 mmap / 共享内存 / 动态链接，
// 演示输出必须一定能出现在串口与截图上。
#pragma once

#include "cream.hpp"

namespace vmdemo {

inline void text(const char* message) {
    unsigned long length = 0;
    while (message[length] != 0) {
        ++length;
    }
    cream_write(1, reinterpret_cast<const unsigned char*>(message), length);
}

inline void dec(unsigned long value) {
    char buffer[24];
    int index = 23;
    buffer[index] = 0;
    if (value == 0) {
        buffer[--index] = '0';
    }
    while (value != 0) {
        buffer[--index] = static_cast<char>('0' + (value % 10));
        value /= 10;
    }
    text(&buffer[index]);
}

inline void hex(unsigned long value) {
    char buffer[24];
    int index = 23;
    buffer[index] = 0;
    if (value == 0) {
        buffer[--index] = '0';
    }
    while (value != 0) {
        int digit = static_cast<int>(value & 0xf);
        buffer[--index] = static_cast<char>(digit < 10 ? '0' + digit : 'a' + digit - 10);
        value >>= 4;
    }
    text("0x");
    text(&buffer[index]);
}

inline void newline() {
    text("\n");
}

}  // namespace vmdemo
