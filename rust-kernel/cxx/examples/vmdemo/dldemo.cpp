// dldemo — 动态链接：装载 libgreet.so、重定位并调用其中的符号。
#include "out.hpp"

extern "C" {
unsigned long cream_dlopen(const char* name);
unsigned long cream_dlsym(unsigned long handle, const char* name);
}

namespace {

typedef long (*AddFn)(long, long);
typedef const char* (*MessageFn)();
typedef void (*EmitFn)();

}  // namespace

extern "C" int main() {
    unsigned long handle = cream_dlopen("libgreet.so");
    if (handle == ~0UL) {
        vmdemo::text("dldemo: dlopen failed\n");
        return 1;
    }
    vmdemo::text("dldemo: libgreet.so base=");
    vmdemo::hex(handle);
    vmdemo::newline();

    AddFn add = reinterpret_cast<AddFn>(cream_dlsym(handle, "lib_add"));
    MessageFn message = reinterpret_cast<MessageFn>(cream_dlsym(handle, "lib_message"));
    EmitFn emit = reinterpret_cast<EmitFn>(cream_dlsym(handle, "lib_emit"));
    if (add == nullptr || message == nullptr || emit == nullptr) {
        vmdemo::text("dldemo: dlsym failed\n");
        return 2;
    }
    vmdemo::text("dldemo: dlsym lib_add=");
    vmdemo::hex(reinterpret_cast<unsigned long>(add));
    vmdemo::text(" lib_message=");
    vmdemo::hex(reinterpret_cast<unsigned long>(message));
    vmdemo::text(" lib_emit=");
    vmdemo::hex(reinterpret_cast<unsigned long>(emit));
    vmdemo::newline();
    vmdemo::text("dldemo: lib_add(2,3)=");
    vmdemo::dec(static_cast<unsigned long>(add(2, 3)));
    vmdemo::newline();
    vmdemo::text("dldemo: lib_message()=");
    vmdemo::text(message());
    vmdemo::newline();
    emit();
    vmdemo::text("dldemo: lib_emit() returned\n");
    return 0;
}
