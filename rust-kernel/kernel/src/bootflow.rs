// CreamOS startup menu. Installation and firmware actions are explicitly guarded.
use super::*;

const BG: [u8; 3] = [9, 13, 26];
const PANEL: [u8; 3] = [20, 28, 50];
const PANEL_SELECTED: [u8; 3] = [30, 42, 72];
const INK: [u8; 3] = [240, 244, 252];
const MUTED: [u8; 3] = [150, 164, 192];
const ACCENT: [u8; 3] = [110, 170, 250];
const WARN: [u8; 3] = [240, 190, 110];

#[derive(Clone, Copy)]
pub enum BootAction {
    Live,
    Terminal,
    Firmware,
}

#[derive(Clone, Copy)]
enum EntryAction {
    Install,
    Live,
    Terminal,
    Firmware,
}

struct BootEntry {
    label: &'static str,
    desc: &'static str,
    action: EntryAction,
}

const BOOT_ENTRIES: [BootEntry; 4] = [
    BootEntry {
        label: "动态系统 (Live CreamOS)",
        desc: "进入动态桌面，不修改磁盘",
        action: EntryAction::Live,
    },
    BootEntry {
        label: "安装到磁盘",
        desc: "图形化安装程序：重建分区并写入系统",
        action: EntryAction::Install,
    },
    BootEntry {
        label: "终端",
        desc: "启动文本终端与内建 shell",
        action: EntryAction::Terminal,
    },
    BootEntry {
        label: "BIOS 菜单",
        desc: "重启后按 Del / F2 / Esc 进入固件设置",
        action: EntryAction::Firmware,
    },
];

struct BootState {
    screen: u8,
    menu_sel: u8,
    action: BootAction,
    done: bool,
    pending_install: bool,
}

impl BootState {
    fn new() -> Self {
        Self {
            screen: 0,
            menu_sel: 0,
            action: BootAction::Live,
            done: false,
            pending_install: false,
        }
    }
}

fn paint(
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
    desktop: &mut DesktopState,
    state: &BootState,
    clip: ClipRect,
) {
    crate::gfx::begin_frame();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return;
    }
    set_stage_fill(desktop.display_fill);
    let (dx, dy) = screen_to_design(width, height, desktop.mouse_x, desktop.mouse_y);
    ui::set_pointer(dx, dy);
    let wallpaper = ui::wallpaper_for(desktop);
    let mut frame_guard = gfx::frame_surface(width, height);
    {
        let surface = frame_guard.as_mut().expect("frame surface is allocated");
        let mut canvas = Canvas {
            surface,
            info,
            wallpaper,
            clip,
            map: Map::IDENTITY,
        };
        canvas.rounded_rect(0, 0, width, height, 0, BG, 255);
        match state.screen {
            0 => draw_menu(&mut canvas, state),
            1 => draw_install_notice(&mut canvas),
            2 => draw_firmware_notice(&mut canvas),
            _ => {}
        }
    }
    if let Some(surface) = frame_guard.as_ref() {
        gfx::present_region(
            surface,
            framebuffer.buffer_mut(),
            info,
            clip.left,
            clip.top,
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
    }
}

fn header(canvas: &mut Canvas<'_>, title: &str, subtitle: &str) {
    canvas.design_rect(0, 0, DESIGN_WIDTH, 96, 0, PANEL, 255);
    canvas.design_rect(0, 94, DESIGN_WIDTH, 2, 0, ACCENT, 255);
    canvas.design_text(70, 26, "CreamOS", ACCENT);
    canvas.design_heading(210, 20, title, INK);
    canvas.design_text(70, 118, subtitle, MUTED);
}

fn draw_menu(canvas: &mut Canvas<'_>, state: &BootState) {
    const TEXT: [u8; 3] = [222, 226, 234];
    const DIM: [u8; 3] = [128, 136, 150];
    const SELECTED_TEXT: [u8; 3] = [8, 8, 10];
    const ROW_HEIGHT: usize = 44;
    const ROW_TOP: usize = 232;
    const NUMBERS: [&str; 4] = ["1", "2", "3", "4"];

    canvas.design_rect(0, 0, DESIGN_WIDTH, DESIGN_HEIGHT, 0, [0, 0, 0], 255);
    let x = 90usize;
    canvas.design_heading(x, 96, "CreamOS Boot Manager", TEXT);
    canvas.design_text(x, 152, "CreamOS 0.1.11", DIM);

    for (index, entry) in BOOT_ENTRIES.iter().enumerate() {
        let selected = state.menu_sel as usize == index;
        let foreground = if selected { SELECTED_TEXT } else { TEXT };
        let description = if selected { SELECTED_TEXT } else { DIM };
        let y = ROW_TOP + index * ROW_HEIGHT;
        if selected {
            canvas.design_rect(x - 14, y - 6, 1120, ROW_HEIGHT + 4, 0, INK, 255);
        }
        canvas.design_text(x, y, NUMBERS[index], foreground);
        canvas.design_text(x + 28, y, ")", foreground);
        canvas.design_text(x + 60, y, entry.label, foreground);
        canvas.design_text(x + 410, y, entry.desc, description);
    }

    let help_y = ROW_TOP + BOOT_ENTRIES.len() * ROW_HEIGHT + 32;
    canvas.design_text(
        x,
        help_y,
        "↑ / ↓ 选择   Enter 确认   1-4 快速选择",
        DIM,
    );
    canvas.design_text(
        x,
        help_y + ROW_HEIGHT,
        "安装项会进入图形化安装程序；BIOS 项会重启并提示进入固件设置。",
        DIM,
    );
}

fn draw_install_notice(canvas: &mut Canvas<'_>) {
    header(canvas, "安装到磁盘", "CreamOS native Rust installer");
    canvas.design_heading(70, 190, "原生 Rust 安装器尚未实现", WARN);
    canvas.design_text(70, 260, "此选项不会创建分区、格式化或写入磁盘。", INK);
    canvas.design_text(70, 380, "按 Enter 或 Esc 返回启动菜单。", MUTED);
    draw_button(canvas, 70, 470, "返回启动菜单", true);
}

fn draw_firmware_notice(canvas: &mut Canvas<'_>) {
    header(canvas, "BIOS / UEFI 菜单", "Firmware setup");
    canvas.design_heading(70, 190, "固件设置由主板控制", INK);
    canvas.design_text(70, 260, "操作系统无法直接打开 BIOS/UEFI 设置界面。", MUTED);
    canvas.design_text(
        70,
        320,
        "确认重启后，请立即按 Del、F2 或 Esc；QEMU 通常使用 Esc。",
        MUTED,
    );
    canvas.design_text(70, 380, "按 Enter 重启，按 Esc 返回启动菜单。", WARN);
    draw_button(canvas, 70, 470, "重启到固件画面", true);
    draw_button(canvas, 520, 470, "返回启动菜单", false);
}

fn draw_button(canvas: &mut Canvas<'_>, x: usize, y: usize, label: &str, primary: bool) {
    let color = if primary { PANEL_SELECTED } else { PANEL };
    let text_color = if primary { INK } else { MUTED };
    canvas.design_rect(x, y, 400, 60, 12, color, 255);
    canvas.design_text(x + 24, y + 18, label, text_color);
}

fn select_entry(state: &mut BootState, index: usize) {
    let Some(entry) = BOOT_ENTRIES.get(index) else {
        return;
    };
    state.menu_sel = index as u8;
    match entry.action {
        EntryAction::Install => {
            serial::write_str("Graphical installer requested from the boot menu.\n");
            state.pending_install = true;
        }
        EntryAction::Live => {
            state.action = BootAction::Live;
            state.done = true;
        }
        EntryAction::Terminal => {
            state.action = BootAction::Terminal;
            state.done = true;
        }
        EntryAction::Firmware => {
            serial::write_str("Firmware setup selected; confirm to restart.\n");
            state.screen = 2;
        }
    }
}

fn key(state: &mut BootState, byte: u8) {
    match state.screen {
        0 => match byte {
            9 | KEY_DOWN | b's' | b'S' => {
                state.menu_sel = (state.menu_sel + 1) % BOOT_ENTRIES.len() as u8;
            }
            KEY_UP | b'w' | b'W' => {
                state.menu_sel = if state.menu_sel == 0 {
                    BOOT_ENTRIES.len() as u8 - 1
                } else {
                    state.menu_sel - 1
                };
            }
            b'1'..=b'4' => select_entry(state, usize::from(byte - b'1')),
            b'\r' | b'\n' | b' ' => select_entry(state, state.menu_sel as usize),
            _ => {}
        },
        1 => match byte {
            b'\r' | b'\n' | b' ' | 27 => state.screen = 0,
            _ => {}
        },
        2 => match byte {
            b'\r' | b'\n' | b' ' => {
                state.action = BootAction::Firmware;
                state.done = true;
            }
            27 => state.screen = 0,
            _ => {}
        },
        _ => state.screen = 0,
    }
}

fn click(state: &mut BootState, x: usize, y: usize) {
    match state.screen {
        0 => {
            const ROW_TOP: usize = 226;
            const ROW_HEIGHT: usize = 44;
            if !(76..=1210).contains(&x) || y < ROW_TOP {
                return;
            }
            let index = (y - ROW_TOP) / ROW_HEIGHT;
            if index < BOOT_ENTRIES.len() && y < ROW_TOP + index * ROW_HEIGHT + 48 {
                select_entry(state, index);
            }
        }
        1 => {
            if (70..=470).contains(&x) && (470..=530).contains(&y) {
                state.screen = 0;
            }
        }
        2 => {
            if (70..=470).contains(&x) && (470..=530).contains(&y) {
                state.action = BootAction::Firmware;
                state.done = true;
            } else if (520..=920).contains(&x) && (470..=530).contains(&y) {
                state.screen = 0;
            }
        }
        _ => state.screen = 0,
    }
}

pub fn run(
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
    desktop: &mut DesktopState,
) -> BootAction {
    let mut state = BootState::new();
    let mut shift = false;
    let mut mouse_parser = MousePacketParser::new();
    let width = info.width;
    let height = info.height;
    serial::write_str("CreamOS startup menu ready; select 1-4 or use arrows and Enter.\n");
    paint(
        framebuffer,
        info,
        desktop,
        &state,
        ClipRect::new(0, 0, width, height),
    );

    while !state.done {
        let previous_screen = state.screen;
        let previous_selection = state.menu_sel;
        match read_input_event(&mut shift, &mut mouse_parser) {
            InputEvent::Mouse(event) => {
                desktop.mouse_packets = desktop.mouse_packets.saturating_add(1);
                let old_buttons = desktop.mouse_buttons;
                desktop.mouse_x = (desktop.mouse_x as isize + event.dx as isize)
                    .clamp(0, width.saturating_sub(1) as isize)
                    as usize;
                desktop.mouse_y = (desktop.mouse_y as isize + event.dy as isize)
                    .clamp(0, height.saturating_sub(1) as isize)
                    as usize;
                let clicked = event.buttons & 1 != 0 && old_buttons & 1 == 0;
                desktop.mouse_buttons = event.buttons;
                if clicked {
                    let (x, y) =
                        screen_to_design(width, height, desktop.mouse_x, desktop.mouse_y);
                    click(&mut state, x, y);
                }
            }
            InputEvent::Key(byte) | InputEvent::Serial(byte) => key(&mut state, byte),
            InputEvent::Frame | InputEvent::Tick => {}
        }
        if state.pending_install {
            state.pending_install = false;
            crate::installui::run(framebuffer, info, desktop);
            paint(
                framebuffer,
                info,
                desktop,
                &state,
                ClipRect::new(0, 0, width, height),
            );
            continue;
        }
        if !state.done && state.screen != previous_screen {
            paint(
                framebuffer,
                info,
                desktop,
                &state,
                ClipRect::new(0, 0, width, height),
            );
        } else if !state.done && state.menu_sel != previous_selection {
            let clip = super::design_rect_clip(
                widgets::Rect::new(76, 190, 1120, 230),
                width,
                height,
            );
            paint(framebuffer, info, desktop, &state, ClipRect::new(0, 0, width, height));
        }
    }

    match state.action {
        BootAction::Live => serial::write_str("Boot menu: starting Live desktop.\n"),
        BootAction::Terminal => serial::write_str("Boot menu: starting terminal.\n"),
        BootAction::Firmware => serial::write_str("Boot menu: restarting for firmware setup.\n"),
    }
    state.action
}
