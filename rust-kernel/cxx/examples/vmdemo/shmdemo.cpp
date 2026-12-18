// shmdemo — 两个进程共享同一块物理内存。
//
// 页首两个字：word[0] 记录最近一次写入的 pid，word[1] 是“已附加进程数”。
// 两个进程都把它加一，然后等它变成 2——只有两次映射指向同一物理页时才会
// 观察到对方的那一次自增。
#include "out.hpp"

extern "C" {
unsigned long cream_shm_open(const char* name, unsigned long size);
unsigned long cream_shm_map(unsigned long id);
}

extern "C" int main() {
    unsigned long id = cream_shm_open("demo", 4096);
    if (id == ~0UL) {
        vmdemo::text("shmdemo: shm_open failed\n");
        return 1;
    }
    unsigned long address = cream_shm_map(id);
    if (address == ~0UL) {
        vmdemo::text("shmdemo: shm_map failed\n");
        return 2;
    }
    unsigned long me = cream_getpid();
    unsigned long* words = reinterpret_cast<unsigned long*>(address);
    // 先看「之前有几个进程写过这一页」，再把自己算进去。
    unsigned long prior = __atomic_fetch_add(&words[1], 1, __ATOMIC_SEQ_CST);
    words[0] = me;

    vmdemo::text("shmdemo: pid ");
    vmdemo::dec(me);
    vmdemo::text(" attached id=");
    vmdemo::dec(id);
    vmdemo::text(" va=");
    vmdemo::hex(address);
    vmdemo::text(" prior_attach_count=");
    vmdemo::dec(prior);
    vmdemo::newline();

    if (prior >= 1) {
        vmdemo::text("shmdemo: pid ");
        vmdemo::dec(me);
        vmdemo::text(" sees attach_count=");
        vmdemo::dec(prior + 1);
        vmdemo::text(": another process already wrote this page\n");
        return 0;
    }

    for (int round = 0; round < 200000; ++round) {
        unsigned long value = __atomic_load_n(&words[1], __ATOMIC_SEQ_CST);
        if (value >= 2) {
            vmdemo::text("shmdemo: pid ");
            vmdemo::dec(me);
            vmdemo::text(" sees attach_count=");
            vmdemo::dec(value);
            vmdemo::text(": the other process is on the same physical page\n");
            return 0;
        }
        cream_yield();
    }
    vmdemo::text("shmdemo: pid ");
    vmdemo::dec(me);
    vmdemo::text(" never saw a second attach\n");
    return 3;
}
