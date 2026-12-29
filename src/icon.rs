//! 程序图标：两段式竖条（左宽右窄），左条靛蓝→紫渐变，右条青绿→天蓝渐变。

pub struct RgbaIcon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

const REF_W: f32 = 30.0;
const REF_H: f32 = 38.0;
const REF_LEFT_W: f32 = 20.0;
const REF_GAP_END: f32 = 23.0;
const REF_RADIUS: f32 = 3.0;

fn lerp(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

fn inside_round_rect(x: f32, y: f32) -> bool {
    let r = REF_RADIUS;
    if x < 0.0 || x > REF_W || y < 0.0 || y > REF_H {
        return false;
    }
    let dx = if x < r {
        r - x
    } else if x > REF_W - r {
        x - (REF_W - r)
    } else {
        0.0
    };
    let dy = if y < r {
        r - y
    } else if y > REF_H - r {
        y - (REF_H - r)
    } else {
        0.0
    };
    dx * dx + dy * dy <= r * r
}

/// 渲染 size×size 的 RGBA 图标（直通 alpha）。
pub fn render_icon(size: u32) -> RgbaIcon {
    let s = size as f32;
    let k = (s * 0.80) / REF_H;
    let off_x = (s - REF_W * k) / 2.0;
    let off_y = (s - REF_H * k) / 2.0;

    // 左条：靛蓝 → 紫；右条：青绿 → 天蓝
    let left_top = (91.0, 108.0, 255.0);
    let left_bottom = (139.0, 92.0, 246.0);
    let right_top = (45.0, 212.0, 191.0);
    let right_bottom = (14.0, 165.0, 233.0);

    const SS: u32 = 4;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0.0f32; 3];
            let mut hits = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let fx = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let fy = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let cx = (fx - off_x) / k;
                    let cy = (fy - off_y) / k;
                    if !inside_round_rect(cx, cy) {
                        continue;
                    }
                    let t = (cy / REF_H).clamp(0.0, 1.0);
                    if cx < REF_LEFT_W {
                        let (r, g, b) = lerp(left_top, left_bottom, t);
                        acc[0] += r;
                        acc[1] += g;
                        acc[2] += b;
                        hits += 1;
                    } else if cx > REF_GAP_END {
                        let (r, g, b) = lerp(right_top, right_bottom, t);
                        acc[0] += r;
                        acc[1] += g;
                        acc[2] += b;
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let idx = ((py * size + px) * 4) as usize;
                let alpha = (hits as f32 / (SS * SS) as f32 * 255.0).round() as u8;
                rgba[idx] = (acc[0] / hits as f32).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (acc[1] / hits as f32).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (acc[2] / hits as f32).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = alpha;
            }
        }
    }
    RgbaIcon {
        rgba,
        width: size,
        height: size,
    }
}

pub fn tray_icon() -> Option<tray_icon::Icon> {
    let img = render_icon(32);
    tray_icon::Icon::from_rgba(img.rgba, img.width, img.height).ok()
}

pub fn window_icon() -> egui::IconData {
    let img = render_icon(64);
    egui::IconData {
        rgba: img.rgba,
        width: img.width,
        height: img.height,
    }
}
