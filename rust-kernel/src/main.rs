use std::path::PathBuf;
use std::process::Command;

fn main() {
    // 指向你编译好的内核文件
    let kernel_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/x86_64-unknown-none/debug/cream-kernel");

    println!("正在启动 QEMU...");
    let mut qemu = Command::new("qemu-system-x86_64");
    
    // 直接用 -kernel 参数加载内核
    qemu.arg("-kernel").arg(kernel_path);
    qemu.arg("-m").arg("2048"); // 2GB 内存
    qemu.arg("-serial").arg("stdio"); // 串口输出
    qemu.arg("-usb").arg("-device").arg("usb-tablet"); // USB鼠标

    let mut child = qemu.spawn().expect("无法启动 QEMU，请检查是否安装！");
    child.wait().expect("QEMU 运行出错");
}