use gpui_kit::Rgba;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenAdjustment {
    pub token: &'static str,
    pub raw_hex: String,
    pub final_hex: String,
    pub raw_contrast: f32,
    pub final_contrast: f32,
    pub delta_l: f32,
    pub delta_e_ok: f32,
    pub target: f32,
}

pub fn sanitize_rgba(c: Rgba) -> Rgba {
    fn fix(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
    Rgba {
        r: fix(c.r),
        g: fix(c.g),
        b: fix(c.b),
        a: fix(c.a),
    }
}

pub fn with_alpha(c: Rgba, a: f32) -> Rgba {
    let mut out = sanitize_rgba(c);
    out.a = if a.is_finite() {
        a.clamp(0.0, 1.0)
    } else {
        1.0
    };
    out
}

pub fn opaque(c: Rgba) -> Rgba {
    with_alpha(c, 1.0)
}

pub fn to_hex_rgb(c: Rgba) -> String {
    let c = sanitize_rgba(c);
    let r = (c.r * 255.0).round() as u8;
    let g = (c.g * 255.0).round() as u8;
    let b = (c.b * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn srgb_to_linear(v: f32) -> f32 {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub fn relative_luminance(c: Rgba) -> f32 {
    let c = sanitize_rgba(c);
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

pub fn contrast_ratio(fg: Rgba, bg: Rgba) -> f32 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Source-over alpha compositing in sRGB (matching GPUI's quad blending onto opaque surfaces).
pub fn composite_over(fg: Rgba, bg: Rgba) -> Rgba {
    let fg = sanitize_rgba(fg);
    let bg = sanitize_rgba(bg);
    let a = fg.a;
    let inv = 1.0 - a;
    sanitize_rgba(Rgba {
        r: fg.r * a + bg.r * inv,
        g: fg.g * a + bg.g * inv,
        b: fg.b * a + bg.b * inv,
        a: 1.0,
    })
}

pub fn rgb_to_oklab(c: Rgba) -> Oklab {
    let c = sanitize_rgba(c);
    let lr = srgb_to_linear(c.r);
    let lg = srgb_to_linear(c.g);
    let lb = srgb_to_linear(c.b);

    let l = (0.412_221_46 * lr + 0.536_332_55 * lg + 0.051_445_995 * lb)
        .max(0.0)
        .cbrt();
    let m = (0.211_903_5 * lr + 0.680_699_5 * lg + 0.107_396_96 * lb)
        .max(0.0)
        .cbrt();
    let s = (0.088_302_46 * lr + 0.281_718_84 * lg + 0.629_978_7 * lb)
        .max(0.0)
        .cbrt();

    Oklab {
        l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    }
}

pub fn oklab_to_rgb(lab: Oklab) -> Rgba {
    let l = if lab.l.is_finite() {
        lab.l.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = if lab.a.is_finite() { lab.a } else { 0.0 };
    let b = if lab.b.is_finite() { lab.b } else { 0.0 };

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let lr = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let lg = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let lb = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    sanitize_rgba(Rgba {
        r: linear_to_srgb(lr),
        g: linear_to_srgb(lg),
        b: linear_to_srgb(lb),
        a: 1.0,
    })
}

pub fn rgb_to_oklch(c: Rgba) -> Oklch {
    let lab = rgb_to_oklab(c);
    Oklch {
        l: lab.l,
        c: (lab.a * lab.a + lab.b * lab.b).sqrt(),
        h: lab.b.atan2(lab.a),
    }
}

pub fn oklch_to_rgb(lch: Oklch) -> Rgba {
    let c = if lch.c.is_finite() {
        lch.c.max(0.0)
    } else {
        0.0
    };
    let h = if lch.h.is_finite() { lch.h } else { 0.0 };
    oklab_to_rgb(Oklab {
        l: lch.l,
        a: c * h.cos(),
        b: c * h.sin(),
    })
}

pub fn delta_e_oklab(c1: Rgba, c2: Rgba) -> f32 {
    let a = rgb_to_oklab(c1);
    let b = rgb_to_oklab(c2);
    let dl = a.l - b.l;
    let da = a.a - b.a;
    let db = a.b - b.b;
    (dl * dl + da * da + db * db).sqrt()
}

pub fn is_dark_bg(bg: Rgba) -> bool {
    relative_luminance(bg) < 0.25
}

/// Steps lightness perceptually in OKLCH while preserving hue and slightly dampening chroma.
pub fn step_surface(base: Rgba, delta_l: f32, chroma_scale: f32) -> Rgba {
    let mut lch = rgb_to_oklch(base);
    lch.l = (lch.l + delta_l).clamp(0.0, 1.0);
    lch.c *= chroma_scale.clamp(0.0, 1.5);
    oklch_to_rgb(lch)
}

/// Shifts a color minimally in OKLCH lightness (holding hue & chroma) to meet `min_ratio`
/// against every opaque background in `bgs`. Falls back to reducing chroma only if pure
/// L=0/1 at full chroma cannot satisfy `min_ratio`.
pub fn ensure_contrast_against(
    raw: Rgba,
    bgs: &[Rgba],
    min_ratio: f32,
    prefer_lighter: bool,
    token: &'static str,
    log: &mut Vec<TokenAdjustment>,
) -> Rgba {
    let raw = opaque(raw);
    if bgs.is_empty() {
        return raw;
    }
    let min_cr = |c: Rgba| -> f32 {
        bgs.iter()
            .map(|&bg| contrast_ratio(c, opaque(bg)))
            .fold(f32::INFINITY, f32::min)
    };
    let raw_cr = min_cr(raw);
    if raw_cr >= min_ratio {
        return raw;
    }

    let orig_lch = rgb_to_oklch(raw);

    let search_direction = |go_lighter: bool, chroma: f32| -> Option<Rgba> {
        let mut lo = if go_lighter { orig_lch.l } else { 0.0 };
        let mut hi = if go_lighter { 1.0 } else { orig_lch.l };
        let extreme = oklch_to_rgb(Oklch {
            l: if go_lighter { hi } else { lo },
            c: chroma,
            h: orig_lch.h,
        });
        if min_cr(extreme) < min_ratio {
            return None;
        }
        let mut best = extreme;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            let cand = oklch_to_rgb(Oklch {
                l: mid,
                c: chroma,
                h: orig_lch.h,
            });
            if min_cr(cand) >= min_ratio {
                best = cand;
                if go_lighter {
                    hi = mid;
                } else {
                    lo = mid;
                }
            } else if go_lighter {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(best)
    };

    // Try preferred direction first, then opposite, then progressively desaturate chroma if needed.
    let mut chosen = None;
    for chroma_scale in [1.0, 0.75, 0.5, 0.25, 0.0] {
        let c = orig_lch.c * chroma_scale;
        if let Some(hit) = search_direction(prefer_lighter, c) {
            chosen = Some(hit);
            break;
        }
        if let Some(hit) = search_direction(!prefer_lighter, c) {
            chosen = Some(hit);
            break;
        }
    }

    let final_rgb = chosen.unwrap_or_else(|| {
        let black = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let white = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        if min_cr(white) >= min_cr(black) {
            white
        } else {
            black
        }
    });

    // Quantize to 8-bit sRGB and nudge one step if rounding dipped just below min_ratio.
    let final_rgb = quantize_and_verify(final_rgb, bgs, min_ratio, prefer_lighter);
    let final_cr = min_cr(final_rgb);
    let final_lch = rgb_to_oklch(final_rgb);

    log.push(TokenAdjustment {
        token,
        raw_hex: to_hex_rgb(raw),
        final_hex: to_hex_rgb(final_rgb),
        raw_contrast: raw_cr,
        final_contrast: final_cr,
        delta_l: final_lch.l - orig_lch.l,
        delta_e_ok: delta_e_oklab(raw, final_rgb),
        target: min_ratio,
    });
    final_rgb
}

fn quantize_and_verify(c: Rgba, bgs: &[Rgba], min_ratio: f32, prefer_lighter: bool) -> Rgba {
    let mut r = (c.r.clamp(0.0, 1.0) * 255.0).round() as i32;
    let mut g = (c.g.clamp(0.0, 1.0) * 255.0).round() as i32;
    let mut b = (c.b.clamp(0.0, 1.0) * 255.0).round() as i32;
    let step = if prefer_lighter { 1 } else { -1 };
    let make = |r: i32, g: i32, b: i32| Rgba {
        r: r.clamp(0, 255) as f32 / 255.0,
        g: g.clamp(0, 255) as f32 / 255.0,
        b: b.clamp(0, 255) as f32 / 255.0,
        a: 1.0,
    };
    let ok = |col: Rgba| {
        bgs.iter()
            .all(|&bg| contrast_ratio(col, opaque(bg)) >= min_ratio)
    };
    for _ in 0..8 {
        let col = make(r, g, b);
        if ok(col) {
            return col;
        }
        r += step;
        g += step;
        b += step;
    }
    let col = make(r, g, b);
    if ok(col) {
        return col;
    }
    // Try opposite direction in case prefer_lighter was reversed.
    let mut r2 = (c.r.clamp(0.0, 1.0) * 255.0).round() as i32;
    let mut g2 = (c.g.clamp(0.0, 1.0) * 255.0).round() as i32;
    let mut b2 = (c.b.clamp(0.0, 1.0) * 255.0).round() as i32;
    for _ in 0..8 {
        let col2 = make(r2, g2, b2);
        if ok(col2) {
            return col2;
        }
        r2 -= step;
        g2 -= step;
        b2 -= step;
    }
    make(
        (c.r.clamp(0.0, 1.0) * 255.0).round() as i32,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as i32,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as i32,
    )
}

/// Mixes two opaque colors linearly in OKLab by `t` in `0.0..=1.0`.
pub fn mix_oklab(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let la = rgb_to_oklab(a);
    let lb = rgb_to_oklab(b);
    oklab_to_rgb(Oklab {
        l: la.l + (lb.l - la.l) * t,
        a: la.a + (lb.a - la.a) * t,
        b: la.b + (lb.b - la.b) * t,
    })
}

/// Picks whichever of `fg` or crisp dark/light ink achieves higher contrast on `surface`.
pub fn pick_ink_on(surface: Rgba, dark_pref: Rgba, light_pref: Rgba) -> Rgba {
    if contrast_ratio(dark_pref, surface) >= contrast_ratio(light_pref, surface) {
        opaque(dark_pref)
    } else {
        opaque(light_pref)
    }
}

/// APCA 0.0.98G contrast estimator returning signed Lc value.
pub fn apca_lc(fg: Rgba, bg: Rgba) -> f32 {
    fn lum(c: Rgba) -> f32 {
        let c = sanitize_rgba(c);
        0.212_672_9 * c.r.powf(2.4) + 0.715_152_2 * c.g.powf(2.4) + 0.072_175 * c.b.powf(2.4)
    }
    let mut yt = lum(fg);
    let mut yb = lum(bg);
    if yt <= 0.022 {
        yt += (0.022 - yt).powf(1.414);
    }
    if yb <= 0.022 {
        yb += (0.022 - yb).powf(1.414);
    }
    if (yb - yt).abs() < 0.0005 {
        return 0.0;
    }
    if yb > yt {
        let s = (yb.powf(0.56) - yt.powf(0.57)) * 1.14;
        if s < 0.1 { 0.0 } else { (s - 0.027) * 100.0 }
    } else {
        let s = (yb.powf(0.65) - yt.powf(0.62)) * 1.14;
        if s > -0.1 { 0.0 } else { (s + 0.027) * 100.0 }
    }
}

/// Approximate deuteranopia simulation (Coblis/ColorMatrix coefficients in linear sRGB).
pub fn simulate_deuteranopia(c: Rgba) -> Rgba {
    let c = sanitize_rgba(c);
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);
    sanitize_rgba(Rgba {
        r: linear_to_srgb(0.625 * r + 0.375 * g),
        g: linear_to_srgb(0.700 * r + 0.300 * g),
        b: linear_to_srgb(0.300 * g + 0.700 * b),
        a: c.a,
    })
}

/// Approximate protanopia simulation (Coblis/ColorMatrix coefficients in linear sRGB).
pub fn simulate_protanopia(c: Rgba) -> Rgba {
    let c = sanitize_rgba(c);
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);
    sanitize_rgba(Rgba {
        r: linear_to_srgb(0.56667 * r + 0.43333 * g),
        g: linear_to_srgb(0.55833 * r + 0.44167 * g),
        b: linear_to_srgb(0.24167 * g + 0.75833 * b),
        a: c.a,
    })
}
