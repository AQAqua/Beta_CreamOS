// CreamOS 图形化安装程序（Material 3 Expressive）
//
// 从启动菜单「安装到磁盘」直接进入：纯黑页面 + 黑色卡片 + 淡白色投影，
// 四步流程：欢迎 → 安装位置 → 安装方式 → 安装进度 / 完成。
// 输入同时支持键盘（Enter / Esc / 方向键）与鼠标点击。
use super::*;

const PAGE: [u8; 3] = [0, 0, 0];
const CARD: [u8; 3] = [9, 9, 10];
const CARD_HI: [u8; 3] = [15, 15, 17];
const INK: [u8; 3] = [242, 243, 245];
const DIM: [u8; 3] = [138, 141, 150];
const GLOW: [u8; 3] = [255, 255, 255];
const ACCENT: [u8; 3] = [208, 213, 255];
const ON_ACCENT: [u8; 3] = [12, 12, 14];

const RAIL: [&str; 4] = ["欢迎", "安装位置", "安装方式", "完成"];
const WRITE_STEPS: [&str; 13] = [
    "准备目标磁盘",
    "写入分区表",
    "创建 FAT32 卷",
    "挂载新卷",
    "创建 EFI 目录",
    "写入引导程序",
    "写入安装器",
    "写入 Live 镜像",
    "写入启动配置",
    "写入内核镜像",
    "写入安装说明",
    "校验写入数据",
    "完成",
];

// 卡片与按钮几何（设计坐标 1440x900）
const CARD_X: usize = 430;
const CARD_Y: usize = 176;
const CARD_W: usize = 910;
const CARD_H: usize = 566;
const BTN_W: usize = 240;
const BTN_H: usize = 62;
const BTN_X: usize = CARD_X + CARD_W - BTN_W - 44;
const BTN_Y: usize = CARD_Y + CARD_H - BTN_H - 40;
const BTN2_X: usize = BTN_X - 176;
const BTN2_W: usize = 156;

struct SetupState {
    screen: u8,
    step: u16,
    progress: u16,
    files: u8,
    bytes: u64,
    failed: Option<&'static str>,
    quit: bool,
    capacity_mib: u64,
    started: bool,
}

impl SetupState {
    fn new() -> Self {
        let sectors = storage::capacity_sectors().unwrap_or(0);
        Self {
            screen: 0,
            step: 0,
            progress: 0,
            files: 0,
            bytes: 0,
            failed: None,
            quit: false,
            capacity_mib: sectors * 512 / (1024 * 1024),
            started: false,
        }
    }

    fn stage(&self) -> usize {
        match self.screen {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 3,
        }
    }
}

/// 直接写 surface 的圆角矩形：绕开全局面板样式（它会调亮度、加描边）。
fn raw_round_rect(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    radius: usize,
    color: [u8; 3],
    alpha: u8,
) {
    if width == 0 || height == 0 || alpha == 0 {
        return;
    }
    // 直接写 surface 时必须自己做设计坐标 → 屏幕坐标的换算（不能依赖 Canvas 的私有方法）。
    let screen_w = canvas.info.width;
    let screen_h = canvas.info.height;
    let x = x * screen_w / DESIGN_WIDTH;
    let y = y * screen_h / DESIGN_HEIGHT;
    let width = (width * screen_w / DESIGN_WIDTH).max(1);
    let height = height * screen_h / DESIGN_HEIGHT;
    let radius = (radius * screen_w / DESIGN_WIDTH).max(1);
    if height == 0 {
        return;
    }
    let r = radius.min(width / 2).min(height / 2) as isize;
    let mut row = 0usize;
    while row < height {
        let mut inset = 0isize;
        let dy = if (row as isize) < r {
            r - row as isize - 1
        } else if (row as isize) >= height as isize - r {
            row as isize - (height as isize - r)
        } else {
            0
        };
        if dy > 0 {
            let mut k = 0isize;
            while k < r {
                if r * r - dy * dy >= (r - k) * (r - k) {
                    break;
                }
                k += 1;
            }
            inset = k;
        }
        let left = x as isize + inset;
        let right = (x + width) as isize - inset;
        if right > left && left >= 0 {
            let rect = gfx::RectI::new(left as usize, y + row, (right - left) as usize, 1);
            canvas.surface.fill_rect(rect, color, alpha);
        }
        row += 1;
    }
}

/// 带淡白色光晕的黑色卡片：光晕与卡片都直接画在 surface 上。
fn glow_card(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    radius: usize,
) {
    let rings = 5usize;
    let mut ring = rings;
    while ring > 0 {
        let pad = ring * 5;
        let alpha = (2 + (rings - ring) as u8 * 2) as u8;
        raw_round_rect(
            canvas,
            x.saturating_sub(pad),
            y.saturating_sub(pad),
            width + pad * 2,
            height + pad * 2,
            radius + pad,
            GLOW,
            alpha,
        );
        ring -= 1;
    }
    raw_round_rect(canvas, x, y, width, height, radius, CARD, 255);
}

fn pill(canvas: &mut Canvas<'_>, x: usize, y: usize, width: usize, height: usize, label: &str, primary: bool) {
    if primary {
        canvas.design_rect(x, y, width, height, height / 2, INK, 255);
        let text_width = canvas.design_text_width(label);
        canvas.design_text(x + (width - text_width) / 2, y + height / 2 - 8, label, ON_ACCENT);
    } else {
        canvas.design_rect(x, y, width, height, height / 2, CARD_HI, 255);
        let text_width = canvas.design_text_width(label);
        canvas.design_text(x + (width - text_width) / 2, y + height / 2 - 8, label, INK);
    }
}

fn rail(canvas: &mut Canvas<'_>, state: &SetupState) {
    let active = state.stage();
    let mut index = 0usize;
    while index < RAIL.len() {
        let y = 232 + index * 92;
        let selected = index == active;
        let done = index < active;
        if selected {
            canvas.design_rect(84, y - 16, 300, 68, 22, CARD_HI, 255);
            canvas.design_rect(84, y - 16, 300, 68, 22, GLOW, 8);
        }
        let marker = if done { "✓" } else { "" };
        canvas.design_text(108, y, &alloc::format!("{:02}", index + 1), if selected { ACCENT } else { DIM });
        canvas.design_text(150, y, RAIL[index], if selected { INK } else { DIM });
        if !marker.is_empty() {
            canvas.design_text(336, y, marker, ACCENT);
        }
        index += 1;
    }
}

fn paint(
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
    desktop: &mut DesktopState,
    state: &SetupState,
    clip: ClipRect,
) {
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return;
    }
    crate::gfx::begin_frame();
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
        canvas.rounded_rect(0, 0, width, height, 0, PAGE, 255);
        canvas.design_heading(96, 64, "CreamOS", INK);
        canvas.design_text(96, 112, "安装程序", DIM);
        canvas.design_text(1150, 72, "0.1.11", DIM);
        rail(&mut canvas, state);

        glow_card(&mut canvas, CARD_X, CARD_Y, CARD_W, CARD_H, 36);

        match state.screen {
            0 => screen_welcome(&mut canvas, state),
            1 => screen_location(&mut canvas, state),
            2 => screen_options(&mut canvas, state),
            3 => screen_progress(&mut canvas, state),
            _ => screen_done(&mut canvas, state),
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

fn screen_welcome(canvas: &mut Canvas<'_>, state: &SetupState) {
    let x = CARD_X + 56;
    let mut y = CARD_Y + 64;
    canvas.design_heading(x, y, "把 CreamOS 装到这台电脑上", INK);
    y += 62;
    let lines = [
        "原生 Rust 内核、自带 FAT32 写入引擎，安装完成后可直接从目标磁盘启动。",
        "安装会清空目标磁盘：分区表、FAT32 卷与引导文件都会被重写。",
        "想先看看效果可以不装，回到启动菜单选择「动态系统」。",
    ];
    for line in lines {
        canvas.design_circle(x + 5, y + 8, 3, ACCENT, 255);
        canvas.design_text(x + 22, y, line, DIM);
        y += 46;
    }
    y += 18;
    canvas.design_text(x, y, &alloc::format!("检测到目标磁盘：{} MiB", state.capacity_mib), INK);
    pill(canvas, BTN_X, BTN_Y, BTN_W, BTN_H, "开始安装", true);
    pill(canvas, BTN2_X, BTN_Y, BTN2_W, BTN_H, "取消", false);
}

fn screen_location(canvas: &mut Canvas<'_>, state: &SetupState) {
    let x = CARD_X + 56;
    let mut y = CARD_Y + 64;
    canvas.design_heading(x, y, "选择安装位置", INK);
    y += 58;
    canvas.design_text(
        x,
        y,
        "安装程序会在这块磁盘上创建 EFI 系统分区并写入系统文件。",
        DIM,
    );
    y += 52;
    canvas.design_rect(x, y, 690, 96, 24, CARD_HI, 255);
    canvas.design_rect(x, y, 690, 96, 24, GLOW, 10);
    canvas.design_circle(x + 34, y + 48, 12, ACCENT, 255);
    canvas.design_circle(x + 34, y + 48, 5, ON_ACCENT, 255);
    canvas.design_text(x + 64, y + 24, "本地磁盘 · EFI 系统分区", INK);
    canvas.design_text(
        x + 64,
        y + 54,
        &alloc::format!("{} MiB 可用 · 将写入约 11 MB 系统文件", state.capacity_mib),
        DIM,
    );
    pill(canvas, BTN_X, BTN_Y, BTN_W, BTN_H, "下一步", true);
    pill(canvas, BTN2_X, BTN_Y, BTN2_W, BTN_H, "返回", false);
}

fn screen_options(canvas: &mut Canvas<'_>, _state: &SetupState) {
    let x = CARD_X + 56;
    let mut y = CARD_Y + 64;
    canvas.design_heading(x, y, "安装方式", INK);
    y += 58;
    canvas.design_text(x, y, "当前只提供整盘安装：适合新机器或可清空的磁盘。", DIM);
    y += 46;
    canvas.design_rect(x, y, 690, 84, 22, CARD_HI, 255);
    canvas.design_rect(x, y, 690, 84, 22, GLOW, 12);
    canvas.design_text(x + 28, y + 20, "清除整盘并安装", INK);
    canvas.design_text(x + 28, y + 48, "重建分区表，写入引导程序与系统文件", DIM);
    canvas.design_text(x + 620, y + 30, "✓", ACCENT);
    y += 106;
    canvas.design_text(x, y, "安装完成后可在启动菜单里选择「动态系统」继续使用 Live 模式。", DIM);
    pill(canvas, BTN_X, BTN_Y, BTN_W, BTN_H, "开始安装", true);
    pill(canvas, BTN2_X, BTN_Y, BTN2_W, BTN_H, "返回", false);
}

fn screen_progress(canvas: &mut Canvas<'_>, state: &SetupState) {
    let x = CARD_X + 56;
    let mut y = CARD_Y + 64;
    canvas.design_heading(x, y, "正在安装", INK);
    y += 58;
    let index = (state.step as usize).min(WRITE_STEPS.len() - 1);
    canvas.design_text(x, y, WRITE_STEPS[index], DIM);
    y += 46;
    canvas.design_rect(x, y, 690, 14, 7, CARD_HI, 255);
    let filled = 690 * state.progress as usize / 100;
    if filled > 0 {
        canvas.design_rect(x, y, filled.max(14), 14, 7, ACCENT, 255);
    }
    y += 40;
    canvas.design_text(
        x,
        y,
        &alloc::format!("{}%  ·  已写入 {} 个文件", state.progress, state.files),
        INK,
    );
    y += 44;
    canvas.design_text(x, y, "请不要断电或关闭计算机。", DIM);
}

fn screen_done(canvas: &mut Canvas<'_>, state: &SetupState) {
    let x = CARD_X + 56;
    let mut y = CARD_Y + 64;
    if let Some(error) = state.failed {
        canvas.design_heading(x, y, "安装没有完成", INK);
        y += 58;
        canvas.design_text(x, y, error, DIM);
        y += 44;
        canvas.design_text(x, y, "磁盘可能不可写，或目标空间不足。可以回到菜单重试。", DIM);
    } else {
        canvas.design_heading(x, y, "安装完成", INK);
        y += 58;
        canvas.design_text(
            x,
            y,
            &alloc::format!(
                "已写入 {} 个文件，共 {} MB",
                state.files,
                state.bytes / (1024 * 1024)
            ),
            DIM,
        );
        y += 44;
        canvas.design_text(x, y, "重新启动后，固件会从这块磁盘引导 CreamOS。", DIM);
    }
    pill(canvas, BTN_X, BTN_Y, BTN_W, BTN_H, "返回菜单", true);
}

fn click(state: &mut SetupState, x: usize, y: usize, width: usize, height: usize) {
    let _ = width;
    let _ = height;
    let in_primary = x >= BTN_X && x <= BTN_X + BTN_W && y >= BTN_Y && y <= BTN_Y + BTN_H;
    let in_secondary = x >= BTN2_X && x <= BTN2_X + BTN2_W && y >= BTN_Y && y <= BTN_Y + BTN_H;
    if in_primary {
        advance(state);
    } else if in_secondary {
        back(state);
    }
}

fn advance(state: &mut SetupState) {
    match state.screen {
        0 => state.screen = 1,
        1 => state.screen = 2,
        2 => {
            state.screen = 3;
            state.started = true;
        }
        _ => state.quit = true,
    }
}

fn back(state: &mut SetupState) {
    match state.screen {
        0 => state.quit = true,
        1 => state.screen = 0,
        2 => state.screen = 1,
        _ => {
            if state.progress >= 100 || state.failed.is_some() {
                state.quit = true;
            }
        }
    }
}

fn key(state: &mut SetupState, byte: u8) {
    match byte {
        b'\r' | b'\n' | b' ' => advance(state),
        27 => back(state),
        KEY_DOWN | b's' | b'S' | 9 => advance(state),
        _ => {}
    }
}

fn run_install(
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
    desktop: &mut DesktopState,
    state: &mut SetupState,
) {
    let fb = framebuffer as *mut FrameBuffer;
    let ds = desktop as *mut DesktopState;
    let st = state as *mut SetupState;
    let card_clip = design_rect_clip(
        widgets::Rect::new(CARD_X, CARD_Y, CARD_W, CARD_H),
        info.width,
        info.height,
    );
    let mut last_percent = 0u16;
    let result = crate::installer::install(
        &mut |_text: &str| unsafe {
            let state_ref = &mut *st;
            state_ref.step = state_ref.step.saturating_add(1);
            state_ref.files = (state_ref.step / 2).min(5) as u8;
            let percent = (state_ref.step * 8).min(90);
            if percent > state_ref.progress {
                state_ref.progress = percent;
            }
            paint(&mut *fb, info, &mut *ds, state_ref, card_clip);
        },
        &mut |done: u64, total: u64| unsafe {
            let state_ref = &mut *st;
            if total == 0 {
                return;
            }
            let percent = ((done * 92 / total) + 6).min(99) as u16;
            if percent < last_percent + 2 {
                return;
            }
            last_percent = percent;
            state_ref.progress = percent;
            paint(&mut *fb, info, &mut *ds, state_ref, card_clip);
        },
    );
    match result {
        Ok(report) => {
            state.files = report.files as u8;
            state.bytes = report.bytes;
            state.progress = 100;
            state.step = WRITE_STEPS.len() as u16;
        }
        Err(error) => state.failed = Some(error),
    }
    state.screen = 4;
}

pub fn run(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, desktop: &mut DesktopState) {
    let mut state = SetupState::new();
    let width = info.width;
    let height = info.height;
    let full_clip = ClipRect::new(0, 0, width, height);
    let mut shift = false;
    let mut mouse_parser = MousePacketParser::new();
    serial::write_str("CreamOS graphical installer: welcome screen.\n");
    paint(framebuffer, info, desktop, &state, full_clip);

    while !state.quit {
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
                    let (x, y) = screen_to_design(width, height, desktop.mouse_x, desktop.mouse_y);
                    let before = state.screen;
                    click(&mut state, x, y, width, height);
                    if state.screen != before {
                        paint(framebuffer, info, desktop, &state, full_clip);
                    }
                }
            }
            InputEvent::Key(byte) | InputEvent::Serial(byte) => {
                let before = state.screen;
                key(&mut state, byte);
                if state.started && state.screen == 3 {
                    paint(framebuffer, info, desktop, &state, full_clip);
                    run_install(framebuffer, info, desktop, &mut state);
                    paint(framebuffer, info, desktop, &state, full_clip);
                    serial::write_str("CreamOS graphical installer: installation finished.\n");
                    continue;
                }
                if state.screen != before {
                    paint(framebuffer, info, desktop, &state, full_clip);
                }
            }
            InputEvent::Frame | InputEvent::Tick => {}
        }
    }
    serial::write_str("CreamOS graphical installer: closed.\n");
}
