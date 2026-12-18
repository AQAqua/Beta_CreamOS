// console.rs — CreamOS 文本控制台 + 内建 shell（2026-12-01）
//
// 开机默认落到本控制台（framebuffer 文本网格 + 行编辑），不再是图形桌面。
// 图形桌面（wm/ui/tokens + 8 个应用）保留为可按需启动的一层：`desktop` / `gui`。
use super::*;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const BG: [u8; 3] = [10, 12, 16];
const FG: [u8; 3] = [228, 234, 242];
const ACCENT: [u8; 3] = [122, 186, 255];
const WARN: [u8; 3] = [242, 184, 118];

const MAX_COLS: usize = 96;
const MAX_ROWS: usize = 40;

pub struct Console {
    cols: usize,
    rows: usize,
    cell_w: usize,
    cell_h: usize,
    scale: usize,
    left: usize,
    top: usize,
    wallpaper: Wallpaper,
    lines: [[u8; MAX_COLS]; MAX_ROWS],
    lens: [u16; MAX_ROWS],
    colors: [[u8; 3]; MAX_ROWS],
    ink: [u8; 3],
    row: usize,
    col: usize,
}

impl Console {
    fn new(info: FrameBufferInfo, wallpaper: Wallpaper) -> Self {
        let scale = if info.height >= 1500 { 2 } else { 1 };
        let mut advance = 10usize;
        let mut code = 0x20u8;
        while code <= 0x7e {
            let glyph = crate::atlas_glyph(crate::FONT_ATLAS, crate::FONT_RECORD_SIZE, code as char);
            if glyph.advance > advance {
                advance = glyph.advance;
            }
            code += 1;
        }
        let cell_w = (advance + 2) * scale;
        let cell_h = (crate::FONT_CELL_SIZE + 4) * scale;
        let left = 28 * scale;
        let top = 22 * scale;
        let cols = (info.width.saturating_sub(left * 2) / cell_w.max(1)).clamp(20, MAX_COLS);
        let rows = (info.height.saturating_sub(top * 2) / cell_h.max(1)).clamp(6, MAX_ROWS);
        Console {
            cols,
            rows,
            cell_w,
            cell_h,
            scale,
            left,
            top,
            wallpaper,
            lines: [[0u8; MAX_COLS]; MAX_ROWS],
            lens: [0u16; MAX_ROWS],
            colors: [[0u8; 3]; MAX_ROWS],
            ink: FG,
            row: 0,
            col: 0,
        }
    }

    fn set_ink(&mut self, ink: [u8; 3]) {
        self.ink = ink;
    }

    fn clear(&mut self) {
        self.lines = [[0u8; MAX_COLS]; MAX_ROWS];
        self.lens = [0u16; MAX_ROWS];
        self.colors = [[0u8; 3]; MAX_ROWS];
        self.row = 0;
        self.col = 0;
    }

    fn scroll(&mut self) {
        for row in 1..self.rows {
            self.lines[row - 1] = self.lines[row];
            self.lens[row - 1] = self.lens[row];
            self.colors[row - 1] = self.colors[row];
        }
        self.lines[self.rows - 1] = [0u8; MAX_COLS];
        self.lens[self.rows - 1] = 0;
        self.colors[self.rows - 1] = [0u8; 3];
    }

    fn newline(&mut self) {
        self.col = 0;
        self.row += 1;
        if self.row >= self.rows {
            self.scroll();
            self.row = self.rows - 1;
        }
    }

    fn put(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.col = 0,
            8 | 127 => {
                if self.col > 0 {
                    self.col -= 1;
                    let row = self.row;
                    self.lens[row] = self.col as u16;
                }
            }
            0x20..=0x7e => {
                if self.col >= self.cols {
                    self.newline();
                }
                let row = self.row;
                let col = self.col;
                if col < MAX_COLS {
                    self.lines[row][col] = byte;
                    self.colors[row] = self.ink;
                    self.col = col + 1;
                    self.lens[row] = (col + 1) as u16;
                }
            }
            _ => {}
        }
    }

    fn write(&mut self, text: &str) {
        for byte in text.bytes() {
            self.put(byte);
        }
    }

    fn write_line(&mut self, text: &str) {
        self.write(text);
        self.put(b'\n');
    }

    fn warn_line(&mut self, text: &str) {
        let ink = self.ink;
        self.set_ink(WARN);
        self.write(text);
        self.set_ink(ink);
        self.put(b'\n');
    }

    fn write_u64(&mut self, mut value: u64) {
        if value == 0 {
            self.put(b'0');
            return;
        }
        let mut digits = [0u8; 20];
        let mut count = 0usize;
        while value > 0 {
            digits[19 - count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
        }
        for index in (20 - count)..20 {
            let digit = digits[index];
            self.put(digit);
        }
    }

    fn write_hex_byte(&mut self, value: u8) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        self.put(HEX[(value >> 4) as usize]);
        self.put(HEX[(value & 0x0f) as usize]);
    }

    /// 用 `prompt + input` 重画当前行（行编辑时用）。
    fn show_input(&mut self, prompt: &str, input: &str) {
        self.row = self.row.min(self.rows - 1);
        let row = self.row;
        self.lens[row] = 0;
        self.col = 0;
        self.set_ink(ACCENT);
        for byte in prompt.bytes() {
            self.put(byte);
        }
        self.set_ink(FG);
        for byte in input.bytes() {
            self.put(byte);
        }
    }

    fn draw_row(&self, canvas: &mut crate::Canvas<'_>, row: usize) {
        let y = self.top + row * self.cell_h;
        let length = (self.lens[row] as usize).min(self.cols).min(MAX_COLS);
        for col in 0..length {
            let character = self.lines[row][col];
            if character == 0 || character == b' ' {
                continue;
            }
            let x = self.left + col * self.cell_w;
            let color = self.colors[row];
            let mut byte = [0u8; 1];
            byte[0] = character;
            if let Ok(text) = core::str::from_utf8(&byte) {
                canvas.text_with_atlas(
                    x,
                    y,
                    text,
                    self.scale,
                    color,
                    crate::FONT_ATLAS,
                    crate::FONT_CELL_SIZE,
                    crate::FONT_RECORD_SIZE,
                );
            }
        }
    }

    fn paint(&mut self, framebuffer: &mut FrameBuffer, info: FrameBufferInfo) {
        let width = info.width;
        let height = info.height;
        if width == 0 || height == 0 {
            return;
        }
        let mut frame_guard = crate::gfx::frame_surface(width, height);
        {
            let surface = match frame_guard.as_mut() {
                Some(surface) => surface,
                None => return,
            };
            let mut canvas = crate::Canvas {
                surface,
                info,
                wallpaper: self.wallpaper,
                clip: crate::ClipRect::new(0, 0, width, height),
                map: crate::Map::IDENTITY,
            };
            canvas.rounded_rect(0, 0, width, height, 0, BG, 255);
            for row in 0..self.rows {
                self.draw_row(&mut canvas, row);
            }
            let cursor_x = self.left + self.col.min(self.cols) * self.cell_w;
            let cursor_y = self.top + self.row.min(self.rows.saturating_sub(1)) * self.cell_h;
            canvas.rounded_rect(
                cursor_x,
                cursor_y + 2 * self.scale,
                self.cell_w.saturating_sub(2).max(2),
                2 * self.scale,
                0,
                ACCENT,
                255,
            );
        }
        if let Some(surface) = frame_guard.as_ref() {
            crate::gfx::present(surface, framebuffer.buffer_mut(), info);
        }
    }

    fn paint_input(&mut self, framebuffer: &mut FrameBuffer, info: FrameBufferInfo) {
        let width = info.width;
        let row = self.row.min(self.rows.saturating_sub(1));
        let top = self.top + row * self.cell_h;
        let height = self.cell_h.min(info.height.saturating_sub(top));
        if width == 0 || height == 0 {
            return;
        }

        let mut frame_guard = crate::gfx::frame_surface(width, info.height);
        {
            let surface = match frame_guard.as_mut() {
                Some(surface) => surface,
                None => return,
            };
            let mut canvas = crate::Canvas {
                surface,
                info,
                wallpaper: self.wallpaper,
                clip: crate::ClipRect::new(0, top, width, top + height),
                map: crate::Map::IDENTITY,
            };
            canvas.rounded_rect(0, top, width, height, 0, BG, 255);
            self.draw_row(&mut canvas, row);
            let cursor_x = self.left + self.col.min(self.cols) * self.cell_w;
            canvas.rounded_rect(
                cursor_x,
                top + 2 * self.scale,
                self.cell_w.saturating_sub(2).max(2),
                2 * self.scale,
                0,
                ACCENT,
                255,
            );
        }
        if let Some(surface) = frame_guard.as_ref() {
            crate::gfx::present_region(surface, framebuffer.buffer_mut(), info, 0, top, width, height);
        }
    }
}

// ---------------------------------------------------------------------------
// shell
// ---------------------------------------------------------------------------

fn normalize(cwd: &str, argument: &str) -> String {
    let mut combined = String::new();
    if argument.starts_with('/') {
        combined.push_str(argument);
    } else {
        combined.push_str(cwd);
        if !combined.ends_with('/') {
            combined.push('/');
        }
        combined.push_str(argument);
    }
    let mut stack: Vec<String> = Vec::new();
    for part in combined.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            stack.pop();
            continue;
        }
        stack.push(String::from(part));
    }
    let mut path = String::from("/");
    for (index, part) in stack.iter().enumerate() {
        if index > 0 {
            path.push('/');
        }
        path.push_str(part.as_str());
    }
    path
}

fn split_mount(path: &str) -> (&'static str, String) {
    if path == "/fat32" || path.starts_with("/fat32/") {
        ("/fat32", String::from(path[6..].trim_start_matches('/')))
    } else if path == "/ext4" || path.starts_with("/ext4/") {
        ("/ext4", String::from(path[5..].trim_start_matches('/')))
    } else {
        ("/", String::from(path.trim_start_matches('/')))
    }
}

fn print_entry(con: &mut Console, name: &[u8], size: u64, is_dir: bool) {
    con.write("  ");
    let length = name.len().min(255);
    let mut buffer = [0u8; 255];
    buffer[..length].copy_from_slice(&name[..length]);
    let text = core::str::from_utf8(&buffer[..length]).unwrap_or("?");
    con.write(text);
    if is_dir {
        con.write_line("/");
    } else {
        con.write("   ");
        con.write_u64(size);
        con.write_line(" B");
    }
}

fn list_directory(path: &str, con: &mut Console) {
    let (mount, relative) = split_mount(path);
    match mount {
        "/ext4" => {
            let mut infos: Vec<crate::ext4::Ext4FileInfo> = Vec::new();
            for _ in 0..32 {
                infos.push(crate::ext4::Ext4FileInfo::empty());
            }
            match crate::ext4::ext4_list_files(2, &mut infos) {
                Ok(count) => {
                    if count == 0 {
                        con.write_line("(empty)");
                    }
                    for index in 0..count {
                        let name = infos[index].name;
                        let length = infos[index].name_length.min(256);
                        let size = infos[index].size;
                        let is_dir = infos[index].is_dir;
                        print_entry(con, &name[..length], size, is_dir);
                    }
                }
                Err(error) => con.warn_line(error),
            }
        }
        "/fat32" => {
            list_fat32(con);
        }
        _ => {
            if !crate::storage::filesystem_ready() {
                con.warn_line("ls: FAT16 volume is not mounted");
                return;
            }
            let mut infos: Vec<crate::storage::FileInfo> = Vec::new();
            for _ in 0..48 {
                infos.push(crate::storage::FileInfo::empty());
            }
            match crate::storage::list_dir(&relative, &mut infos) {
                Ok(count) => {
                    if count == 0 {
                        con.write_line("(empty)");
                    }
                    for index in 0..count {
                        let name = infos[index].name;
                        let length = infos[index].name_length.min(32);
                        let size = infos[index].size;
                        let is_dir = infos[index].is_dir;
                        print_entry(con, &name[..length], size, is_dir);
                    }
                }
                Err(error) => con.warn_line(error),
            }
        }
    }
}

fn print_text(con: &mut Console, bytes: &[u8]) {
    let mut line = String::new();
    let mut printed = 0usize;
    for &byte in bytes {
        if byte == b'\r' {
            continue;
        }
        if byte == b'\n' {
            con.write_line(&line);
            line.clear();
            printed += 1;
            if printed >= 400 {
                return;
            }
            continue;
        }
        line.push(if byte == b'\t' {
            ' '
        } else if (0x20..=0x7e).contains(&byte) {
            byte as char
        } else {
            '.'
        });
        if line.len() >= 160 {
            con.write_line(&line);
            line.clear();
            printed += 1;
            if printed >= 400 {
                return;
            }
        }
    }
    if !line.is_empty() {
        con.write_line(&line);
    }
}

fn cat_file(path: &str, con: &mut Console) {
    let (mount, relative) = split_mount(path);
    let mut buffer = vec![0u8; 8192];
    let result = match mount {
        "/fat32" => crate::fat32::fat32_read_file(&relative, &mut buffer),
        "/ext4" => crate::ext4::ext4_read_file(&relative, &mut buffer),
        _ => crate::storage::read_file(&relative, &mut buffer),
    };
    match result {
        Ok(Some(length)) => {
            let shown = length.min(buffer.len());
            print_text(con, &buffer[..shown]);
        }
        Ok(None) => con.warn_line("cat: no such file"),
        Err(error) => con.warn_line(error),
    }
}

fn directory_exists(path: &str) -> Result<bool, &'static str> {
    let (mount, relative) = split_mount(path);
    if mount != "/" {
        return Ok(true);
    }
    if !crate::storage::filesystem_ready() {
        return Err("FAT16 volume is not mounted");
    }
    let mut infos: Vec<crate::storage::FileInfo> = Vec::new();
    for _ in 0..8 {
        infos.push(crate::storage::FileInfo::empty());
    }
    crate::storage::list_dir(&relative, &mut infos).map(|_| true)
}

fn show_mounts(con: &mut Console) {
    con.write_line("mount table:");
    con.write("  /        FAT16  ");
    con.write_line(if crate::storage::filesystem_ready() {
        "mounted (read/write)"
    } else {
        "not mounted"
    });
    con.write("  /fat32   FAT32  ");
    con.write_line(if crate::fat32::fat32_is_mounted() {
        "mounted (read/write)"
    } else {
        "not mounted"
    });
    con.write("  /ext4    ext4   ");
    con.write_line(if crate::ext4::ext4_is_mounted() {
        "mounted (read-only)"
    } else {
        "not mounted"
    });
    if let Some(sectors) = crate::storage::capacity_sectors() {
        con.write("  block device: ");
        con.write_u64(sectors.saturating_mul(512) / (1024 * 1024));
        con.write(" MiB");
        con.put(b'\n');
    }
    let mounts = crate::VFS.lock().list_mounts();
    con.write("  vfs: ");
    for (index, entry) in mounts.iter().enumerate() {
        if index > 0 {
            con.write(" ");
        }
        con.write(entry.as_str());
    }
    con.put(b'\n');
}

fn print_help(con: &mut Console) {
    con.write_line("commands:");
    con.write_line("  help              show this list");
    con.write_line("  about             show OS and shell information");
    con.write_line("  ls [path]         list a directory (FAT16 volume / ext4 root)");
    con.write_line("  cat <file>        print a text file");
    con.write_line("  cd [path]         change directory");
    con.write_line("  pwd               print working directory");
    con.write_line("  mount             show mounts and block device");
    con.write_line("  mem | disk | net  show memory, storage, and network status");
    con.write_line("  usbtest           verify USB MSC read/write/delete");
    con.write_line("  userdemo          run the ring3 syscall smoke test");
    con.write_line("  mmapdemo          map a file (shared/private) and msync it back");
    con.write_line("  shmdemo           two processes share one physical page");
    con.write_line("  dldemo            load libgreet.so and resolve its symbols");
    con.write_line("  shm               list shared memory regions and their frames");
    con.write_line("  schedtest         exercise kernel task preemption and exit");
    con.write_line("  cluster           FAT32 cluster map (free runs, fragment score) + alloc/free selftest");
    con.write_line("  macro list|define|rec|end|run|del   record and replay shell command macros");
    con.write_line("  forkdemo          ring3 fork/wait lifecycle with parent reaping");
    con.write_line("  ext4write         create and read back a file on the writable ext4 mount");
    con.write_line("  asmdemo           assembly/Rust ABI probe + self-check interrupt stub");
    con.write_line("  membudget         embedded resource budget (heap, framebuffer, per-process cost)");
    con.write_line("  clear             clear the screen");
    con.write_line("  desktop | gui     start the graphical desktop environment");
    con.write_line("  open desktop      start the graphical desktop environment");
    con.write_line("  reboot            reboot the machine");
}

fn reboot() -> ! {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") 0x64u16, in("al") 0xfeu8);
    }
    loop {
        unsafe {
            core::arch::asm!("hlt");
        }
    }
}

fn start_desktop(
    con: &mut Console,
    desktop: &mut DesktopState,
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
) {
    con.write_line("starting the graphical desktop environment...");
    con.write_line("(press Esc at the CreamOS prompt to come back to the console)");
    con.paint(framebuffer, info);
    crate::desktop_session(Some(framebuffer), Some(info), desktop);
    con.write_line("returned to text console");
}

fn usb_storage_self_test(con: &mut Console) {
    const TEST_FILE: &str = "USBTEST.TXT";
    const PAYLOAD: &[u8] = b"CreamOS USB MSC read-write self-test\r\n";

    if !crate::usb_msc::msc_ready() {
        con.warn_line("usbtest: no USB mass-storage device is ready");
        crate::serial::write_str("USB MSC self-test: skipped; device not ready\n");
        return;
    }
    if !crate::storage::fat16_is_mounted() {
        con.warn_line("usbtest: FAT16 is not mounted on the USB storage device");
        crate::serial::write_str("USB MSC self-test: skipped; FAT16 not mounted\n");
        return;
    }

    let mut existing = [0u8; 64];
    match crate::storage::read_file(TEST_FILE, &mut existing) {
        Ok(Some(_)) => {
            con.warn_line("usbtest: USBTEST.TXT already exists; it was not modified");
            crate::serial::write_str("USB MSC self-test: refused; USBTEST.TXT already exists\n");
            return;
        }
        Ok(None) => {}
        Err(error) => {
            con.warn_line(error);
            crate::serial::write_str("USB MSC self-test: read check failed: ");
            crate::serial::write_str(error);
            crate::serial::write_str("\n");
            return;
        }
    }

    if let Err(error) = crate::storage::write_file(TEST_FILE, PAYLOAD) {
        con.write("usbtest: write failed: ");
        con.warn_line(error);
        crate::serial::write_str("USB MSC self-test: write failed: ");
        crate::serial::write_str(error);
        crate::serial::write_str("\n");
        if let Err(cleanup_error) = crate::storage::delete_file(TEST_FILE) {
            con.write("usbtest: cleanup failed: ");
            con.warn_line(cleanup_error);
            crate::serial::write_str("USB MSC self-test: cleanup failed: ");
            crate::serial::write_str(cleanup_error);
            crate::serial::write_str("\n");
        }
        return;
    }

    let mut readback = [0u8; PAYLOAD.len()];
    match crate::storage::read_file(TEST_FILE, &mut readback) {
        Ok(Some(length)) if length == PAYLOAD.len() && readback == PAYLOAD => {}
        Ok(Some(_)) | Ok(None) => {
            con.warn_line("usbtest: read-back data did not match");
            crate::serial::write_str("USB MSC self-test: read-back mismatch\n");
            if let Err(error) = crate::storage::delete_file(TEST_FILE) {
                con.write("usbtest: cleanup failed: ");
                con.warn_line(error);
                crate::serial::write_str("USB MSC self-test: cleanup failed: ");
                crate::serial::write_str(error);
                crate::serial::write_str("\n");
            }
            return;
        }
        Err(error) => {
            con.write("usbtest: read-back failed: ");
            con.warn_line(error);
            crate::serial::write_str("USB MSC self-test: read-back failed: ");
            crate::serial::write_str(error);
            crate::serial::write_str("\n");
            if let Err(cleanup_error) = crate::storage::delete_file(TEST_FILE) {
                con.write("usbtest: cleanup failed: ");
                con.warn_line(cleanup_error);
                crate::serial::write_str("USB MSC self-test: cleanup failed: ");
                crate::serial::write_str(cleanup_error);
                crate::serial::write_str("\n");
            }
            return;
        }
    }

    match crate::storage::delete_file(TEST_FILE) {
        Ok(()) => {
            con.write_line("USB MSC read/write self-test passed; temporary file removed");
            crate::serial::write_str("USB MSC self-test: PASS (read/write/delete)\n");
        }
        Err(error) => {
            con.write("usbtest: data verified, but temporary file cleanup failed: ");
            con.warn_line(error);
            crate::serial::write_str("USB MSC self-test: data verified; cleanup failed: ");
            crate::serial::write_str(error);
            crate::serial::write_str("\n");
        }
    }
}

fn run_command(
    command: &str,
    cwd: &mut String,
    con: &mut Console,
    desktop: &mut DesktopState,
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut parts = trimmed.split_whitespace();
    let name = parts.next().unwrap_or("");
    let argument = parts.next().unwrap_or("");
    // 宏定义需要拿到第一个词之后的完整剩余串（含空格），不能用 split_whitespace 的第二个词。
    let raw_args = trimmed.get(name.len()..).unwrap_or("").trim();
    match name {
        "install" => run_install(con),
        "help" => print_help(con),
        "about" | "version" => {
            con.write_line("CreamOS 0.1.11 - native x86_64 Rust kernel");
            con.write_line("The text shell is the boot environment; run 'desktop' to open the GUI.");
        }
        "pwd" => {
            let current = cwd.clone();
            con.write_line(current.as_str());
        }
        "ls" => {
            let target = if argument.is_empty() {
                cwd.clone()
            } else {
                normalize(cwd, argument)
            };
            list_directory(&target, con);
        }
        "cat" => {
            if argument.is_empty() {
                con.warn_line("cat: missing file name");
            } else {
                let target = normalize(cwd, argument);
                cat_file(&target, con);
            }
        }
        "cd" => {
            let target = if argument.is_empty() || argument == "~" {
                String::from("/")
            } else {
                normalize(cwd, argument)
            };
            match directory_exists(&target) {
                Ok(true) => *cwd = target,
                Ok(false) => con.warn_line("cd: no such directory"),
                Err(error) => con.warn_line(error),
            }
        }
        "mount" => show_mounts(con),
        "mem" => {
            con.write("usable RAM: ");
            con.write_u64(crate::USABLE_MEMORY_MIB.load(core::sync::atomic::Ordering::Relaxed));
            con.write_line(" MiB (bootloader memory map)");
        }
        "disk" => match crate::storage::capacity_sectors() {
            Some(sectors) => {
                con.write("block device: ");
                con.write_u64(sectors.saturating_mul(512) / (1024 * 1024));
                con.write(" MiB, ");
                con.write_u64(sectors);
                con.write_line(" sectors");
                con.write_line(if crate::storage::fat16_is_mounted() {
                    "FAT16: mounted read/write"
                } else {
                    "FAT16: not mounted"
                });
            }
            None => con.write_line("no block device is connected"),
        },
        "net" => match crate::network::mac_address() {
            Some(mac) => {
                con.write("VirtIO Ethernet MAC ");
                for (index, byte) in mac.iter().enumerate() {
                    if index > 0 {
                        con.put(b':');
                    }
                    con.write_hex_byte(*byte);
                }
                con.write(" tx=");
                con.write_u64(crate::network::tx_frames());
                con.write(" rx=");
                con.write_u64(crate::network::rx_frames());
                con.put(b'\n');
            }
            None => con.write_line("no VirtIO network device is initialized"),
        },
        "clear" => con.clear(),
        "usbtest" => usb_storage_self_test(con),
        "cxxdemo" => run_cxx_demo(con),
        "mmapdemo" => {
            run_guest_session(con, "mmapdemo", &[MMAP_DEMO_ELF]);
        }
        "shmdemo" => {
            run_guest_session(con, "shmdemo", &[SHM_DEMO_ELF, SHM_DEMO_ELF]);
            con.write_line("shared memory regions after the session:");
            for line in crate::mmap::shm_report() {
                con.write_line(&line);
            }
        }
        "dldemo" => {
            run_guest_session(con, "dldemo", &[DL_DEMO_ELF]);
        }
        "shm" => {
            for line in crate::mmap::shm_report() {
                con.write_line(&line);
            }
        }
        "userdemo" => match crate::userland::run_smoke_test() {
            Ok(exit_code) => {
                crate::proc::note_guest("userdemo", exit_code);
                con.write("ring3 user task exited with code ");
                con.write_u64(exit_code);
                con.put(b'\n');
            }
            Err(error) => {
                con.write("userdemo failed: ");
                con.warn_line(error);
            }
        },
        "schedtest" => match crate::threads::scheduler_smoke_test() {
            Ok([first, second]) => {
                con.write("kernel tasks completed: ");
                con.write_u64(first);
                con.write(" / ");
                con.write_u64(second);
                con.put(b'\n');
            }
            Err(_) => {
                con.warn_line("schedtest failed: scheduler unavailable or task creation failed");
            }
        },
        "reboot" => {
            con.write_line("rebooting...");
            con.paint(framebuffer, info);
            reboot();
        }
        "desktop" | "gui" => start_desktop(con, desktop, framebuffer, info),
        "open" if argument == "desktop" || argument == "gui" => {
            start_desktop(con, desktop, framebuffer, info);
        }
        "open" => con.warn_line("usage: open desktop"),
        "rawtest" => rawtest(con),
        "fstest" => vfs_selftest(con),
        "cluster" => cluster_demo(con),
        "macro" => shell_macro_command(raw_args, cwd, con, desktop, framebuffer, info),
        "forkdemo" => fork_demo(con),
        "ext4write" => ext4_write_demo(con),
        "asmdemo" => asm_demo(con),
        "membudget" => mem_budget(con, info),
        "ps" => process_list(con),
        "mv" => {
            let mut parts = argument.split_whitespace();
            match (parts.next(), parts.next()) {
                (Some(from), Some(to)) => {
                    let from = normalize(cwd, from);
                    let to = normalize(cwd, to);
                    match crate::vfs::VFS.lock().rename(&from, &to) {
                        Ok(size) => {
                            con.write("mv: ");
                            con.write(&from);
                            con.write(" -> ");
                            con.write(&to);
                            con.write(", ");
                            con.write_u64(size as u64);
                            con.write_line(" bytes");
                        }
                        Err(error) => con.warn_line(error),
                    }
                }
                _ => con.warn_line("usage: mv <from> <to>"),
            }
        }
        "display" | "gpu" => {
            let request = String::from(trimmed);
            let text = crate::display::command_text(&request);
            for line in text.lines() {
                con.write_line(line);
            }
        }
        _ => {
            con.write(name);
            con.warn_line(": command not found (try 'help')");
        }
    }
}

/// `fstest`：在真实挂载点上跑 create / stat / read / copy / rename / remove。
fn vfs_selftest(con: &mut Console) {
    let mounts = crate::vfs::VFS.lock().mounts();
    con.write("fstest: mounts");
    for (path, writable) in &mounts {
        con.write(" ");
        con.write(path);
        con.write(if *writable { "(rw)" } else { "(ro)" });
    }
    con.write_line("");
    let base = if mounts.iter().any(|(path, _)| path == "/fat32") {
        "/fat32"
    } else {
        "/"
    };
    // FAT16 只支持 8.3 短名，超长会被驱动直接拒绝，所以用 FS.TXT / FS2.TXT / FS3.TXT。
    let first = normalize(base, "FS.TXT");
    let second = normalize(base, "FS2.TXT");
    let third = normalize(base, "FS3.TXT");
    let payload = b"CreamOS VFS selftest payload 0123456789\n";
    con.write("fstest: base ");
    con.write_line(base);
    let mut failures = 0u32;
    let mut vfs = crate::vfs::VFS.lock();
    match vfs.create(&first, payload) {
        Ok(()) => con.write_line("fstest: create ok"),
        Err(error) => {
            failures += 1;
            con.write("fstest: create FAILED ");
            con.warn_line(error);
        }
    }
    match vfs.stat(&first) {
        Ok((kind, size)) => {
            con.write("fstest: stat ");
            con.write(kind);
            con.write(" size ");
            con.write_u64(size as u64);
            con.write_line("");
        }
        Err(error) => {
            failures += 1;
            con.write("fstest: stat FAILED ");
            con.warn_line(error);
        }
    }
    match vfs.read_all(&first) {
        Ok(data) => {
            let same = data.as_slice() == payload;
            con.write("fstest: read_back ");
            con.write_u64(data.len() as u64);
            con.write(" bytes ");
            con.write_line(if same { "match" } else { "MISMATCH" });
            if !same {
                failures += 1;
            }
        }
        Err(error) => {
            failures += 1;
            con.write("fstest: read FAILED ");
            con.warn_line(error);
        }
    }
    match vfs.copy(&first, &second) {
        Ok(size) => {
            con.write("fstest: copy ");
            con.write_u64(size as u64);
            con.write_line(" bytes");
        }
        Err(error) => {
            failures += 1;
            con.write("fstest: copy FAILED ");
            con.warn_line(error);
        }
    }
    match vfs.rename(&second, &third) {
        Ok(size) => {
            con.write("fstest: rename ");
            con.write_u64(size as u64);
            con.write(" bytes, old_gone ");
            con.write(if vfs.exists(&second) { "false" } else { "true" });
            con.write(" new_present ");
            con.write_line(if vfs.exists(&third) { "true" } else { "false" });
        }
        Err(error) => {
            failures += 1;
            con.write("fstest: rename FAILED ");
            con.warn_line(error);
        }
    }
    for path in [&first, &third] {
        if let Err(error) = vfs.remove(path) {
            failures += 1;
            con.write("fstest: cleanup FAILED ");
            con.warn_line(error);
        }
    }
    drop(vfs);
    con.write("fstest: result ");
    con.write(if failures == 0 { "PASS" } else { "FAIL" });
    con.write(" failures ");
    con.write_u64(failures as u64);
    con.write_line("");
}

/// `ps`：最近一次用户态会话的进程表快照。
fn process_list(con: &mut Console) {
    con.write("ps: session ");
    con.write_line(if crate::proc::active() { "running" } else { "idle" });
    match crate::proc::last_report() {
        Some((rows, ticks, switches, wall)) => {
            con.write_line("ps: pid name ticks switches writes exit");
            for row in rows {
                con.write("ps: ");
                con.write_u64(row.pid);
                con.write(" ");
                con.write(row.name);
                con.write(" ");
                con.write_u64(row.ticks);
                con.write(" ");
                con.write_u64(row.switches);
                con.write(" ");
                con.write_u64(row.writes);
                con.write(" ");
                match row.exit_code {
                    Some(code) => con.write_u64(code),
                    None => con.write("running"),
                }
                con.write_line("");
            }
            con.write("ps: totals ticks ");
            con.write_u64(ticks);
            con.write(" switches ");
            con.write_u64(switches);
            con.write(" wall ");
            con.write_u64(wall);
            con.write_line("");
        }
        None => con.write_line("ps: no user session yet (run 'userdemo' first)"),
    }
    let tasks = crate::threads::snapshot();
    con.write("ps: kernel tasks ");
    con.write_u64(tasks.len() as u64);
    con.write_line("");
    if !tasks.is_empty() {
        con.write_line("ps: id name state nice runtime_ns");
        for (id, name, state, nice, runtime_ns) in tasks {
            con.write("ps: ");
            con.write_u64(id);
            con.write(" ");
            con.write(&name);
            con.write(" ");
            con.write(state);
            con.write(" ");
            if nice < 0 {
                con.write("-");
                con.write_u64((-nice) as u64);
            } else {
                con.write_u64(nice as u64);
            }
            con.write(" ");
            con.write_u64(runtime_ns);
            con.write_line("");
        }
    }
}

fn banner(con: &mut Console) {
    con.set_ink(ACCENT);
    con.write_line("CreamOS 0.1.11  |  text console");
    con.set_ink(FG);
    con.write_line("Rust no_std x86_64 kernel. The console is the default boot target now.");
    con.write_line("The graphical desktop (wm/ui + 8 apps) is kept as a layer: run 'desktop'.");
    con.write("usable RAM: ");
    con.write_u64(crate::USABLE_MEMORY_MIB.load(core::sync::atomic::Ordering::Relaxed));
    con.write_line(" MiB");
    con.write_line("Type 'help' for the command list.");
    con.put(b'\n');
}

pub fn run(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, desktop: &mut DesktopState) -> ! {
    let mut con = Console::new(info, desktop.wallpaper);
    crate::serial::write_str("CreamOS text shell started; type 'help' for commands.\n");
    crate::gfx::begin_frame();
    banner(&mut con);
    let mut shift = false;
    let mut mouse = crate::MousePacketParser::new();
    let mut cwd = String::from("/");
    let mut input = String::new();
    let mut full_redraw = true;
    let mut input_redraw = false;
    loop {
        crate::gfx::begin_frame();
        if full_redraw {
            let mut prompt = String::from("cream:");
            prompt.push_str(cwd.as_str());
            prompt.push_str("$ ");
            con.show_input(&prompt, &input);
            con.paint(framebuffer, info);
            full_redraw = false;
            input_redraw = false;
        } else if input_redraw {
            let mut prompt = String::from("cream:");
            prompt.push_str(cwd.as_str());
            prompt.push_str("$ ");
            con.show_input(&prompt, &input);
            con.paint_input(framebuffer, info);
            input_redraw = false;
        }
        match crate::read_input_event(&mut shift, &mut mouse) {
            crate::InputEvent::Key(byte) | crate::InputEvent::Serial(byte) => {
                match byte {
                    b'\r' | b'\n' => {
                        con.put(b'\n');
                        let line = input.clone();
                        input.clear();
                        shell_execute(&line, &mut cwd, &mut con, desktop, framebuffer, info);
                        full_redraw = true;
                    }
                    8 | 127 => {
                        input.pop();
                        input_redraw = true;
                    }
                    27 => {
                        input.clear();
                        con.put(b'\n');
                        full_redraw = true;
                    }
                    0x20..=0x7e => {
                        if input.len() < 120 {
                            input.push(byte as char);
                            input_redraw = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn list_fat32(con: &mut Console) {
    let root = match crate::fat32::fat32_root_cluster() {
        Ok(cluster) => cluster,
        Err(error) => {
            con.warn_line(error);
            return;
        }
    };
    let mut infos: Vec<crate::fat32::Fat32FileInfo> = Vec::new();
    for _ in 0..48 {
        infos.push(crate::fat32::Fat32FileInfo {
            name: [0u8; 256],
            name_length: 0,
            size: 0,
            is_dir: false,
            first_cluster: 0,
        });
    }
    match crate::fat32::fat32_list_files(root, &mut infos) {
        Ok(count) => {
            if count == 0 {
                con.write_line("(empty)");
            }
            for index in 0..count {
                let name = infos[index].name;
                let length = infos[index].name_length.min(256);
                let size = infos[index].size;
                let is_dir = infos[index].is_dir;
                print_entry(con, &name[..length], size, is_dir);
            }
        }
        Err(error) => con.warn_line(error),
    }
}

fn run_install(con: &mut Console) {
    con.write_line("install: writing CreamOS to the block device (this takes a while)");
    let mut lines: Vec<String> = Vec::new();
    let result = crate::installer::install(
        &mut |text: &str| {
            lines.push(String::from(text));
        },
        &mut |_done: u64, _total: u64| {},
    );
    for line in lines.iter() {
        con.write_line(line.as_str());
    }
    match result {
        Ok(report) => {
            con.set_ink(ACCENT);
            con.write_line(
                alloc::format!(
                    "install: DONE  {} files, {} bytes on {} sectors",
                    report.files, report.bytes, report.sectors
                )
                .as_str(),
            );
            con.set_ink(FG);
            con.write_line("install: reboot and boot from the target disk to verify.");
        }
        Err(error) => con.warn_line(error),
    }
}

fn rawtest(con: &mut Console) {
    let sectors = [100000u64, 100008u64];
    for sector in sectors {
        let mut buffer = [0u8; 512];
        let mut index = 0usize;
        while index < 512 {
            buffer[index] = (sector as u8) ^ 0x5A;
            index += 1;
        }
        if let Err(error) = crate::storage::write_sector(sector, &buffer) {
            con.warn_line(error);
            return;
        }
    }
    let mut readback = [0u8; 512];
    for sector in sectors {
        let _ = crate::storage::read_sector(sector, &mut readback);
        let text = alloc::format!(
            "rawtest sector {} first={:02x} last={:02x}",
            sector, readback[0], readback[511]
        );
        con.write_line(text.as_str());
    }
}

/// `cxxdemo` 命令：把内置的 C++ guest ELF 拉进 ring3 跑一遍。
///
/// ELF 是在构建期用 clang++ + rust-lld + `cxx/creamos.ld` 生成的静态映像，
/// 通过 `include_bytes!` 嵌进内核——这样不依赖数据盘是否挂载，启动后
/// 任何时候都能复现。

// ---------------------------------------------------------------------------
// 2026-12-13：mmap / 共享内存 / 动态链接演示
// ---------------------------------------------------------------------------

/// 演示程序由 `cxx/build-vm-demos.sh` 构建后嵌进内核。
static MMAP_DEMO_ELF: &[u8] = include_bytes!("../assets/mmapdemo.elf");
static SHM_DEMO_ELF: &[u8] = include_bytes!("../assets/shmdemo.elf");
static DL_DEMO_ELF: &[u8] = include_bytes!("../assets/dldemo.elf");

/// 跑一轮 ring3 ELF 会话，并把用户态输出原样打印到控制台。
fn run_guest_session(con: &mut Console, label: &str, images: &[&[u8]]) {
    con.write("--- ");
    con.write(label);
    con.write_line(" ---");
    match crate::proc::run_elf_session(images) {
        Ok(report) => {
            for line in report.output.lines() {
                con.write_line(line);
            }
            con.write("--- ");
            con.write(label);
            con.write(": ");
            con.write_u64(report.processes.len() as u64);
            con.write(" process(es), switches=");
            con.write_u64(report.switches);
            con.write(" ticks=");
            con.write_u64(report.ticks);
            con.write(" wall_ticks=");
            con.write_u64(report.wall_ticks);
            con.put(b'\n');
            let mut failed = 0u64;
            for process in &report.processes {
                if process.exit_code != Some(0) {
                    failed = failed.saturating_add(1);
                }
            }
            if failed == 0 {
                con.write_line("result: all guest processes exited with code 0");
            } else {
                con.write("result: ");
                con.write_u64(failed);
                con.write_line(" guest process(es) did not exit cleanly");
            }
        }
        Err(error) => {
            con.write(label);
            con.write(" failed: ");
            con.warn_line(error);
        }
    }
}

fn run_cxx_demo(con: &mut Console) {
    const DEMO: &[u8] = include_bytes!("../assets/cxxdemo.elf");
    con.write_line("cxx: loading ELF64 C++ guest into ring3 (PML4[255] window)");
    let text = alloc::format!("cxx: image {} bytes", DEMO.len());
    con.write_line(text.as_str());
    match crate::cxxldr::run_elf(DEMO, "cxxdemo") {
        Ok(code) => {
            crate::proc::note_guest("cxxdemo", code);
            let text = alloc::format!("cxx: guest exited with code {}", code);
            con.write_line(text.as_str());
        }
        Err(error) => {
            let text = alloc::format!("cxx: run failed: {}", error);
            con.warn_line(text.as_str());
        }
    }
}

// ===========================================================================
// 第二阶段的控制台命令：簇分配 / 宏 / 进程生命周期 / ext4 写入 / 汇编混编 / 嵌入式预算
// 说明：屏幕上统一用 ASCII 英文（与既有命令风格一致），详细中文设计见
// docs/embedded-design.md。
// ===========================================================================

use crate::kmacros::{kline, kwarn};

/// FAT32 簇分配：统计空闲段 + 分配/释放自检。
fn cluster_demo(con: &mut Console) {
    if !crate::fat32::fat32_is_mounted() {
        kwarn!(con, "cluster: FAT32 is not mounted (attach a FAT32 data disk)");
        return;
    }
    match crate::fat32::fat32_cluster_stats() {
        Ok(stats) => {
            kline!(
                con,
                "cluster: fat32 map total={} free={} used={} bad={} ({}% free)",
                stats.total,
                stats.free,
                stats.used,
                stats.bad,
                stats.free_percent()
            );
            kline!(
                con,
                "cluster: free runs={} longest={} clusters fragment={}",
                stats.free_runs,
                stats.largest_free_run,
                stats.fragment_score()
            );
        }
        Err(error) => {
            kwarn!(con, "cluster: stats failed: {}", error);
            return;
        }
    }
    match crate::fat32::fat32_cluster_selftest() {
        Ok(test) => {
            kline!(
                con,
                "cluster: alloc {} -> first={} chain_len={} free {} -> {}",
                test.requested,
                test.first_cluster,
                test.chain_len,
                test.stats_before.free,
                test.stats_after_alloc.free
            );
            kline!(
                con,
                "cluster: free chain -> free back to {} (fsinfo free={} next={})",
                test.stats_after_free.free,
                test.fsinfo_free,
                test.fsinfo_next
            );
            if test.refilled && test.chain_len == test.requested {
                kline!(con, "cluster: result PASS");
                crate::serial::write_str("cluster selftest: PASS\n");
            } else {
                kwarn!(con, "cluster: result FAIL (chain or free count mismatch)");
                crate::serial::write_str("cluster selftest: FAIL\n");
            }
        }
        Err(error) => kwarn!(con, "cluster: selftest failed: {}", error),
    }
}

/// 进程生命周期：ring3 fork/wait，父进程回收子进程。
fn fork_demo(con: &mut Console) {
    match crate::proc::fork_demo() {
        Ok(report) => {
            kline!(con, "fork: parent pid={} child pid={}", report.parent, report.child);
            kline!(
                con,
                "fork: wait() returned {} for pid {} (child exit={:?})",
                report.wait_status,
                report.child,
                report.child_exit
            );
            kline!(
                con,
                "fork: parent exit code={:?} zombie slots={} switches={}",
                report.parent_exit,
                report.zombies,
                report.switches
            );
            for row in &report.output {
                kline!(con, "  guest| {}", row);
            }
            if report.reaped {
                kline!(con, "fork: result PASS (exit code propagated through wait)");
                crate::serial::write_str("fork demo: PASS\n");
            } else {
                kwarn!(con, "fork: result FAIL (child not reaped)");
            }
        }
        Err(error) => kwarn!(con, "fork: {}", error),
    }
}

/// ext4 可写挂载：建文件、写数据、读回校验。
fn ext4_write_demo(con: &mut Console) {
    if !crate::ext4::ext4_is_mounted() {
        kwarn!(con, "ext4write: ext4 is not mounted (attach an ext4 data disk)");
        return;
    }
    match crate::ext4::ext4_write_demo() {
        Ok(report) => {
            kline!(
                con,
                "ext4write: {} inode={} blocks={} free_blocks {} -> {} free_inodes {} -> {}",
                report.path,
                report.inode,
                report.blocks,
                report.free_blocks_before,
                report.free_blocks_after,
                report.free_inodes_before,
                report.free_inodes_after
            );
            kline!(
                con,
                "ext4write: wrote {} bytes, read back {} bytes, listed_in_dir={}",
                report.bytes_written,
                report.read_back,
                report.dir_listed
            );
            if report.content_match && report.dir_listed {
                kline!(con, "ext4write: result PASS");
                crate::serial::write_str("ext4 write: PASS\n");
            } else {
                kwarn!(con, "ext4write: result FAIL (content mismatch)");
            }
        }
        Err(error) => kwarn!(con, "ext4write: {}", error),
    }
}

/// 汇编与 Rust 混编：ABI 探针 + 自检中断桩。
fn asm_demo(con: &mut Console) {
    let demo = crate::asmx::run_demo();
    kline!(
        con,
        "asmdemo: asmx_add3(7,11,13)={} (expect 31)",
        demo.sum
    );
    kline!(
        con,
        "asmdemo: callee-saved preserved={} (1 = SysV ok, 0 = clobbered)",
        demo.callee_saved
    );
    kline!(
        con,
        "asmdemo: stub frame rsp=0x{:x}",
        demo.frame_rsp
    );
    kline!(
        con,
        "asmdemo: rsp alignment probe={} (0 or 8 = 16-byte aligned frame)",
        demo.stack_align
    );
    kline!(
        con,
        "asmdemo: int 0x82 stub hits {} -> {} (Rust handler ran from asm stub)",
        demo.stub_hits_before,
        demo.stub_hits_after
    );
    if demo.sum == 31
        && demo.callee_saved == 1
        && demo.stub_hits_after == demo.stub_hits_before + 2
    {
        kline!(con, "asmdemo: result PASS");
        crate::serial::write_str("asm demo: PASS\n");
    } else {
        kwarn!(con, "asmdemo: result FAIL");
        crate::serial::write_str("asm demo: FAIL\n");
    }
}

/// 嵌入式资源预算：把 no_std 内核的真实占用列出来（不是估算）。
fn mem_budget(con: &mut Console, info: FrameBufferInfo) {
    let framebuffer_bytes =
        info.width as u64 * info.height as u64 * info.bytes_per_pixel.max(1) as u64;
    kline!(con, "budget: heap region={} KiB", crate::KERNEL_HEAP_SIZE / 1024);
    kline!(
        con,
        "budget: framebuffer={}x{}x{}={} KiB",
        info.width,
        info.height,
        info.bytes_per_pixel,
        framebuffer_bytes / 1024
    );
    if let Ok(stats) = crate::fat32::fat32_cluster_stats() {
        kline!(
            con,
            "budget: fat32 cluster map={} KiB ({} clusters x 4 B)",
            stats.total as u64 * 4 / 1024,
            stats.total
        );
    }
    if let Ok(geometry) = crate::ext4::ext4_geometry() {
        kline!(
            con,
            "budget: ext4 block={} B groups={} free_blocks={} free_inodes={}",
            geometry.block_size,
            geometry.groups,
            geometry.free_blocks,
            geometry.free_inodes
        );
    }
    kline!(
        con,
        "budget: per-process floor = 1 PML4 page + 1 code page + 1 stack page = {} KiB",
        12
    );
    kline!(
        con,
        "budget: kernel task stack={} KiB x {} slots",
        crate::threads::TASK_STACK_SIZE / 1024,
        crate::threads::TASK_SLOTS
    );
    kline!(con, "budget: console profile = text shell + block device + VFS (no GUI, no USB)");
}

// ===========================================================================
// Shell 宏：define / rec / end / run / list / del
// ===========================================================================

struct ShellMacroEntry {
    name: String,
    body: Vec<String>,
}

static SHELL_MACROS: crate::sync::Mutex<Vec<ShellMacroEntry>> =
    crate::sync::Mutex::new(Vec::new());
static SHELL_RECORDING: crate::sync::Mutex<Option<ShellMacroEntry>> =
    crate::sync::Mutex::new(None);
static SHELL_MACRO_DEPTH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 执行一行命令；录制中就顺手记一笔（录制控制命令自身不入录）。
fn shell_execute(
    line: &str,
    cwd: &mut String,
    con: &mut Console,
    desktop: &mut DesktopState,
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
) {
    let trimmed = line.trim();
    if !trimmed.is_empty() && !trimmed.starts_with("macro rec") && trimmed != "macro end" {
        let mut guard = SHELL_RECORDING.lock();
        if let Some(entry) = guard.as_mut() {
            entry.body.push(String::from(trimmed));
        }
    }
    run_command(line, cwd, con, desktop, framebuffer, info);
}

fn shell_macro_command(
    raw: &str,
    cwd: &mut String,
    con: &mut Console,
    desktop: &mut DesktopState,
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
) {
    let mut split = raw.splitn(2, char::is_whitespace);
    let sub = split.next().unwrap_or("").trim();
    let rest = split.next().unwrap_or("").trim();
    match sub {
        "" | "list" => {
            let table = SHELL_MACROS.lock();
            if table.is_empty() {
                kline!(con, "macro: no macros defined");
            } else {
                kline!(con, "macro: {} defined", table.len());
                for entry in table.iter() {
                    kline!(con, "  {} ({} steps)", entry.name, entry.body.len());
                }
            }
        }
        "define" => {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let name = parts.next().unwrap_or("").trim();
            let body = parts.next().unwrap_or("").trim();
            if name.is_empty() || body.is_empty() {
                kwarn!(con, "usage: macro define <name> <cmd1;cmd2;cmd3>");
                return;
            }
            let steps: Vec<String> = body
                .split(';')
                .map(|step| String::from(step.trim()))
                .filter(|step| !step.is_empty())
                .collect();
            let count = steps.len();
            let mut table = SHELL_MACROS.lock();
            table.retain(|entry| entry.name != name);
            table.push(ShellMacroEntry {
                name: String::from(name),
                body: steps,
            });
            kline!(con, "macro: defined {} with {} steps", name, count);
        }
        "rec" => {
            let name = rest.trim();
            if name.is_empty() {
                kwarn!(con, "usage: macro rec <name>");
                return;
            }
            *SHELL_RECORDING.lock() = Some(ShellMacroEntry {
                name: String::from(name),
                body: Vec::new(),
            });
            kline!(con, "macro: recording into {} (run 'macro end' to stop)", name);
        }
        "end" => {
            let mut guard = SHELL_RECORDING.lock();
            match guard.take() {
                Some(entry) => {
                    let count = entry.body.len();
                    let name = entry.name.clone();
                    SHELL_MACROS.lock().push(entry);
                    kline!(con, "macro: recorded {} with {} steps", name, count);
                }
                None => kwarn!(con, "macro: not recording"),
            }
        }
        "del" => {
            let name = rest.trim();
            let mut table = SHELL_MACROS.lock();
            let before = table.len();
            table.retain(|entry| entry.name != name);
            let removed = before != table.len();
            if removed {
                kline!(con, "macro: removed {}", name);
            } else {
                kwarn!(con, "macro: no macro named {}", name);
            }
        }
        "run" => {
            let name = rest.trim();
            let steps = {
                let table = SHELL_MACROS.lock();
                match table.iter().find(|entry| entry.name == name) {
                    Some(entry) => entry.body.clone(),
                    None => {
                        drop(table);
                        kwarn!(con, "macro: no macro named {}", name);
                        return;
                    }
                }
            };
            let depth = SHELL_MACRO_DEPTH.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
            if depth >= 3 {
                SHELL_MACRO_DEPTH.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
                kwarn!(con, "macro: recursion limit reached running {}", name);
                return;
            }
            kline!(con, "macro: run {} ({} steps)", name, steps.len());
            for step in steps.iter() {
                con.write("cream$ ");
                con.write_line(step.as_str());
                shell_execute(step, cwd, con, desktop, framebuffer, info);
            }
            SHELL_MACRO_DEPTH.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
        }
        other => {
            kwarn!(con, "macro: unknown subcommand '{}'", other);
        }
    }
}
