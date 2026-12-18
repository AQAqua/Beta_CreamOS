//! PS/2 控制器驱动，按 Redox drivers 的 `input/ps2d` 移植。
//!
//! 保留 ps2d 的控制器层：`StatusFlags`/`ConfigFlags` 位定义、OBF/IBF 有界轮询、
//! `init()` 的完整命令时序（0xAD/0xA7 关两个端口 → 0x60 写 0x34 配置字节 →
//! 0xAA/0x55 自检 → 键盘 0xFF/0xF5/0xF0+02 → 鼠标初始化 → 0xF4 开上报 →
//! 0x60 回写含 FIRST_INTERRUPT 与 FIRST_TRANSLATE 的配置字节）。
//!
//! 去掉的是 ps2d 的宿主环境依赖：scheme 接入层、orbclient KeyEvent、
//! `std::thread` 超时与 serio 读取循环。这里改成「PIC 上屏蔽 IRQ1/IRQ12 +
//! 输入循环轮询 0x60」的单消费者模型，避免旧版本中断与轮询同读 0x60 抢字节。
//!
//! 扫描码集：设备侧设成集 2，但配置字节开了 FIRST_TRANSLATE，控制器会把它翻
//! 译成集 1 再交给我们，所以这里按集 1 原样入队，交给 main.rs 的
//! `scancode_to_input` 解码（0xE0 前缀 / 0x80 break 的语义与 ps2d state.rs 一致）。

use bitflags::bitflags;
use x86_64::instructions::port::Port;

// ---------- 位定义（照搬 ps2d controller.rs）----------

bitflags! {
    /// 0x64 状态寄存器。
    pub struct StatusFlags: u8 {
        const OUTPUT_FULL = 1;
        const INPUT_FULL = 1 << 1;
        const SYSTEM = 1 << 2;
        const COMMAND = 1 << 3;
        const KEYBOARD_LOCK = 1 << 4;
        const SECOND_OUTPUT_FULL = 1 << 5;
        const TIME_OUT = 1 << 6;
        const PARITY = 1 << 7;
    }
}

bitflags! {
    /// 0x20 读出的控制器配置字节。
    pub struct ConfigFlags: u8 {
        const FIRST_INTERRUPT = 1 << 0;
        const SECOND_INTERRUPT = 1 << 1;
        const POST_PASSED = 1 << 2;
        const CONFIG_RESERVED_3 = 1 << 3;
        const FIRST_DISABLED = 1 << 4;
        const SECOND_DISABLED = 1 << 5;
        const FIRST_TRANSLATE = 1 << 6;
        const CONFIG_RESERVED_7 = 1 << 7;
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum Command {
    ReadConfig = 0x20,
    WriteConfig = 0x60,
    DisableSecond = 0xA7,
    EnableSecond = 0xA8,
    TestController = 0xAA,
    DisableFirst = 0xAD,
    EnableFirst = 0xAE,
    WriteSecond = 0xD4,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum KeyboardCommand {
    EnableReporting = 0xF4,
    SetDefaultsDisable = 0xF5,
    SetDefaults = 0xF6,
    Reset = 0xFF,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum MouseCommand {
    SetSampleRate = 0xF3,
    GetDeviceId = 0xF2,
    EnableReporting = 0xF4,
    Reset = 0xFF,
}

// ---------- 有界轮询（替代 ps2d 的 common::timeout）----------

/// 每次 I/O 等待的自旋上限。足够覆盖真实控制器，又不会在无 i8042 的机器上死等。
const SPIN_LIMIT: u32 = 200_000;

struct Ps2 {
    data: Port<u8>,
    status: Port<u8>,
    command: Port<u8>,
}

impl Ps2 {
    fn new() -> Self {
        Ps2 {
            data: Port::new(0x60),
            status: Port::new(0x64),
            command: Port::new(0x64),
        }
    }

    fn status(&mut self) -> StatusFlags {
        StatusFlags::from_bits_truncate(unsafe { self.status.read() })
    }

    /// 等输出缓冲区满（数据可读）。
    fn wait_read(&mut self) -> Result<(), &'static str> {
        for _ in 0..SPIN_LIMIT {
            if self.status().contains(StatusFlags::OUTPUT_FULL) {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("ps2: read timed out")
    }

    /// 等输入缓冲区空（可以写）。
    fn wait_write(&mut self) -> Result<(), &'static str> {
        for _ in 0..SPIN_LIMIT {
            if !self.status().contains(StatusFlags::INPUT_FULL) {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("ps2: write timed out")
    }

    fn command(&mut self, command: Command) -> Result<(), &'static str> {
        self.wait_write()?;
        unsafe { self.command.write(command as u8) };
        Ok(())
    }

    fn read(&mut self) -> Result<u8, &'static str> {
        self.wait_read()?;
        Ok(unsafe { self.data.read() })
    }

    fn write(&mut self, data: u8) -> Result<(), &'static str> {
        self.wait_write()?;
        unsafe { self.data.write(data) };
        Ok(())
    }

    /// 键盘命令：写一条命令字节，读一个应答。0xFE 表示需要重发。
    fn keyboard_command_inner(&mut self, command: u8) -> Result<u8, &'static str> {
        self.write(command)?;
        match self.read()? {
            0xFE => Err("ps2: keyboard asked to resend"),
            value => Ok(value),
        }
    }

    fn keyboard_command(&mut self, command: KeyboardCommand) -> Result<u8, &'static str> {
        let mut last = Err("ps2: no attempt");
        for _ in 0..4 {
            last = self.keyboard_command_inner(command as u8);
            if last.is_ok() {
                return last;
            }
        }
        last
    }

    /// 带数据字节的键盘命令（用于 0xF0 选集）。
    fn keyboard_command_data(&mut self, command: u8, data: u8) -> Result<u8, &'static str> {
        let mut last = Err("ps2: no attempt");
        for _ in 0..4 {
            let result = (|| -> Result<u8, &'static str> {
                let ack = self.keyboard_command_inner(command)?;
                if ack != 0xFA {
                    return Ok(ack);
                }
                self.write(data)?;
                self.read()
            })();
            if result.is_ok() {
                return result;
            }
            last = result;
        }
        last
    }

    /// 鼠标命令：先 0xD4 把下一个字节路由到第二端口。
    fn mouse_command_inner(&mut self, command: u8) -> Result<u8, &'static str> {
        self.command(Command::WriteSecond)?;
        self.write(command)?;
        match self.read()? {
            0xFE => Err("ps2: mouse asked to resend"),
            value => Ok(value),
        }
    }

    fn mouse_command(&mut self, command: MouseCommand) -> Result<u8, &'static str> {
        let mut last = Err("ps2: no attempt");
        for _ in 0..4 {
            last = self.mouse_command_inner(command as u8);
            if last.is_ok() {
                return last;
            }
        }
        last
    }

    fn mouse_command_data(&mut self, command: MouseCommand, data: u8) -> Result<u8, &'static str> {
        let mut last = Err("ps2: no attempt");
        for _ in 0..4 {
            let result = (|| -> Result<u8, &'static str> {
                let ack = self.mouse_command_inner(command as u8)?;
                if ack != 0xFA {
                    return Ok(ack);
                }
                self.command(Command::WriteSecond)?;
                self.write(data)?;
                self.read()
            })();
            if result.is_ok() {
                return result;
            }
            last = result;
        }
        last
    }

    fn set_config(&mut self, config: ConfigFlags) -> Result<(), &'static str> {
        let mut last = Err("ps2: no attempt");
        for _ in 0..4 {
            let result = (|| -> Result<(), &'static str> {
                self.command(Command::WriteConfig)?;
                self.write(config.bits())?;
                Ok(())
            })();
            if result.is_ok() {
                return result;
            }
            last = result;
        }
        last
    }

    /// 控制器是否真的在线。
    ///
    /// 没有 i8042 时（UTM 的 `PS2Controller => false`、`q35,i8042=off`），端口
    /// 0x64 恒读 0xff：OUTPUT_FULL 永远是 1，`next()` 会无限返回伪鼠标字节，
    /// 把鼠标队列灌满，真正的 USB 鼠标报文反而被丢掉。
    /// 悬空的端口读出来是全 1，真实控制器的状态寄存器空闲时不可能全 1。
    fn present(&mut self) -> bool {
        self.status().bits() != 0xff
    }

    /// 取一个待处理字节。返回 (是否键盘, 数据)。照搬 ps2d 的 `next()`。
    fn next(&mut self) -> Option<(bool, u8)> {
        let status = self.status();
        if status.contains(StatusFlags::OUTPUT_FULL) {
            let data = unsafe { self.data.read() };
            Some((!status.contains(StatusFlags::SECOND_OUTPUT_FULL), data))
        } else {
            None
        }
    }

    fn init_keyboard(&mut self) -> Result<(), &'static str> {
        self.command(Command::EnableFirst)?;

        // 复位键盘：0xFF → 0xFA → 0xAA 自检通过。
        let ack = self.keyboard_command(KeyboardCommand::Reset)?;
        if ack == 0xFA {
            match self.read() {
                Ok(0xAA) => {}
                Ok(other) => log_hex("ps2: keyboard self test bad ", other),
                Err(e) => crate::serial::write_str(e),
            }
        } else {
            log_hex("ps2: keyboard reset rejected ", ack);
        }

        // 置默认并关扫描。
        let ack = self.keyboard_command(KeyboardCommand::SetDefaultsDisable)?;
        if ack != 0xFA {
            log_hex("ps2: keyboard defaults rejected ", ack);
        }

        // 选集 2。控制器随后会按 FIRST_TRANSLATE 翻译成集 1。
        let ack = self.keyboard_command_data(0xF0, 2)?;
        if ack != 0xFA {
            log_hex("ps2: scancode set rejected ", ack);
        }
        Ok(())
    }

    fn init_mouse(&mut self) -> Result<bool, &'static str> {
        self.command(Command::EnableSecond)?;

        let ack = self.mouse_command(MouseCommand::Reset)?;
        if ack == 0xFA {
            match self.read()? {
                0xAA => {}
                other => {
                    log_hex("ps2: mouse self test bad ", other);
                    return Err("ps2: mouse self test failed");
                }
            }
            let _id = self.read()?;
        } else {
            log_hex("ps2: mouse reset rejected ", ack);
            return Err("ps2: mouse reset rejected");
        }

        // 200/100/80 三连采样率开启滚轮扩展包，再读设备 ID。
        let _ = self.mouse_command_data(MouseCommand::SetSampleRate, 200);
        let _ = self.mouse_command_data(MouseCommand::SetSampleRate, 100);
        let _ = self.mouse_command_data(MouseCommand::SetSampleRate, 80);

        let mut extra = false;
        if let Ok(0xFA) = self.mouse_command(MouseCommand::GetDeviceId) {
            if let Ok(id) = self.read() {
                extra = id == 3;
            }
        }

        let _ = self.mouse_command_data(MouseCommand::SetSampleRate, 200);
        Ok(extra)
    }

    /// ps2d 的 `init()`，失败点只记录不 panic —— 引导不能因为键鼠缺失中断。
    fn init(&mut self) -> Result<bool, &'static str> {
        self.command(Command::DisableFirst)?;
        self.command(Command::DisableSecond)?;

        // 先写一个「两个端口都禁用、中断关闭、不做翻译」的配置，确保初始化期间
        // 内核不会把数据读走。
        let config = ConfigFlags::POST_PASSED
            | ConfigFlags::FIRST_DISABLED
            | ConfigFlags::SECOND_DISABLED;
        self.set_config(config)?;

        // 控制器自检，必须回 0x55。
        self.command(Command::TestController)?;
        let result = self.read()?;
        if result != 0x55 {
            log_hex("ps2: controller self test bad ", result);
            return Err("ps2: controller self test failed");
        }

        self.init_keyboard()?;

        let mouse_found = match self.init_mouse() {
            Ok(extra) => {
                crate::serial::write_str("ps2: mouse ready\n");
                extra
            }
            Err(error) => {
                crate::serial::write_str(error);
                crate::serial::write_str("\n");
                false
            }
        };

        // 开键盘上报。应答可能被正在上传的扫描码冲掉，所以只看发送是否成功。
        self.write(KeyboardCommand::EnableReporting as u8)?;

        if mouse_found {
            let _ = self.mouse_command_inner(MouseCommand::EnableReporting as u8);
        }

        // 最终配置：开两个端口、开 FIRST_INTERRUPT、开 FIRST_TRANSLATE。
        let config = ConfigFlags::POST_PASSED
            | ConfigFlags::FIRST_INTERRUPT
            | ConfigFlags::FIRST_TRANSLATE
            | if mouse_found {
                ConfigFlags::SECOND_INTERRUPT
            } else {
                ConfigFlags::SECOND_DISABLED
            };
        self.set_config(config)?;

        Ok(mouse_found)
    }
}

/// 直接往串口打一行「前缀 + 0xXX」。no_std 下不分配，写完即弃。
fn log_hex(prefix: &str, value: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    crate::serial::write_str(prefix);
    crate::serial::write_str("0x");
    let pair = [HEX[(value >> 4) as usize], HEX[(value & 0x0f) as usize]];
    if let Ok(s) = core::str::from_utf8(&pair) {
        crate::serial::write_str(s);
    }
    crate::serial::write_str("\n");
}

/// 初始化整个 PS/2 控制器。失败不会 panic，只把原因写进串口。
///
/// 返回是否找到鼠标。键盘是否存在不影响返回值 —— 由调用方从串口判断。
pub fn init() -> bool {
    // 单消费者模型：PIC 上屏蔽 IRQ1 与 IRQ12，全部改由 `poll()` 读 0x60。
    crate::interrupts::mask_ps2_irqs();

    let mut ps2 = Ps2::new();
    match ps2.init() {
        Ok(mouse) => {
            crate::serial::write_str("ps2: controller initialised; polling mode\n");
            mouse
        }
        Err(error) => {
            crate::serial::write_str(error);
            crate::serial::write_str("\n");
            false
        }
    }
}

/// 把当前所有待处理字节搬进内核队列。键盘字节按集 1 原样入队。
pub fn poll() {
    let mut ps2 = Ps2::new();
    if !ps2.present() {
        return;
    }
    for _ in 0..32 {
        match ps2.next() {
            Some((true, byte)) => crate::interrupts::push_scancode(byte),
            Some((false, byte)) => crate::interrupts::push_mouse_byte(byte),
            None => break,
        }
    }
}