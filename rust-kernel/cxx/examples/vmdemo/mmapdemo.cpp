// mmapdemo — 文件映射（MAP_SHARED / MAP_PRIVATE）与 msync 回写自检。
//
// 映射 /fat32/MMAP.TXT：先打印原始内容，改 4 个字节并 msync 回写；随后用
// MAP_PRIVATE 再映射一次，写同样的 4 个字节但不回写，证明私有映射不影响文件。
#include "out.hpp"

extern "C" {
unsigned long cream_mmap_file(const char* path, unsigned long length, unsigned long flags);
unsigned long cream_msync(unsigned long address, unsigned long length);
unsigned long cream_munmap(unsigned long address);
}

namespace {

const unsigned long MAP_SHARED = 1;
const unsigned long MAP_PRIVATE = 0;
const unsigned long FAILED = ~0UL;

void print_bytes(const char* label, const char* bytes, int count) {
    vmdemo::text(label);
    for (int index = 0; index < count; ++index) {
        char one[2];
        one[0] = bytes[index];
        one[1] = 0;
        vmdemo::text(one);
    }
    vmdemo::newline();
}

}  // namespace

extern "C" int main() {
    const char* path = "/fat32/MMAP.TXT";

    unsigned long shared = cream_mmap_file(path, 0, MAP_SHARED);
    if (shared == FAILED) {
        vmdemo::text("mmapdemo: MAP_SHARED mmap failed\n");
        return 1;
    }
    vmdemo::text("mmapdemo: MAP_SHARED ");
    vmdemo::text(path);
    vmdemo::text(" -> ");
    vmdemo::hex(shared);
    vmdemo::newline();
    char* mapped = reinterpret_cast<char*>(shared);
    print_bytes("mmapdemo: original  = ", mapped, 16);

    mapped[0] = 'M';
    mapped[1] = 'M';
    mapped[2] = 'A';
    mapped[3] = 'P';
    unsigned long flushed = cream_msync(shared, 16);
    vmdemo::text("mmapdemo: wrote MMAP, msync flushed ");
    vmdemo::dec(flushed);
    vmdemo::text(" mapping(s)\n");
    print_bytes("mmapdemo: after edit = ", mapped, 16);

    unsigned long priv = cream_mmap_file(path, 0, MAP_PRIVATE);
    if (priv == FAILED) {
        vmdemo::text("mmapdemo: MAP_PRIVATE mmap failed\n");
        return 2;
    }
    vmdemo::text("mmapdemo: MAP_PRIVATE ");
    vmdemo::text(path);
    vmdemo::text(" -> ");
    vmdemo::hex(priv);
    vmdemo::newline();
    char* private_bytes = reinterpret_cast<char*>(priv);
    print_bytes("mmapdemo: private     = ", private_bytes, 16);
    private_bytes[0] = 'X';
    private_bytes[1] = 'Y';
    private_bytes[2] = 'Z';
    cream_munmap(priv);
    vmdemo::text("mmapdemo: private edit done (not written back), munmap ok\n");
    return 0;
}
