//! Poppler access: positioned glyphs with font styles, the outline, and figure rendering.
//! (The per-character layout, text attributes and outline aren't wrapped by poppler-rs.)

use crate::layout::{Glyph, MathGlyph, Style};
use gtk::cairo;
use gtk::glib;
use gtk::glib::translate::ToGlibPtr;
use poppler::ffi;
use std::ffi::CStr;

pub fn open(path: &str) -> Result<poppler::Document, String> {
    let uri = glib::filename_to_uri(path, None).map_err(|e| e.to_string())?;
    poppler::Document::from_file(&uri, None).map_err(|e| e.to_string())
}

fn style_of(font: &str) -> Style {
    // Drop the subset prefix ("ABCDEF+CMBX12") and compare case-insensitively.
    let f = font.rsplit('+').next().unwrap_or(font).to_ascii_lowercase();
    let has = |ps: &[&str]| ps.iter().any(|p| f.contains(p));
    Style {
        mono: has(&["mono", "courier", "consol", "inconsolata", "code", "cmtt", "sftt", "txtt", "typewriter"]),
        bold: has(&["bold", "black", "heavy", "semibold", "demi", "cmbx", "-medi", "cmb10"]),
        italic: has(&["italic", "oblique", "ital", "cmti", "cmsl", "cmmi", "-it", "mathit"]),
        sub: false,
        sup: false,
        ext: has(&["cmex", "lmex", "msbm", "esint", "mathex", "-ex"]) || f.ends_with("ex10") || f.ends_with("ex9") || f.ends_with("ex8"),
    }
}

struct Attr {
    #[allow(dead_code)]
    start: usize,
    end: usize,
    size: f64,
    style: Style,
}

/// All characters of a page with their position (x and baseline y measured upwards, like PDF
/// coordinates), width, font size and style, in Poppler's reading order.
pub fn glyphs(page: &poppler::Page) -> Vec<Glyph> {
    let (_, h) = page.size();
    let Some(text) = page.text() else { return vec![] };
    let ptr: *mut ffi::PopplerPage = page.to_glib_none().0;
    let mut out = Vec::with_capacity(text.len());
    unsafe {
        let mut rects: *mut ffi::PopplerRectangle = std::ptr::null_mut();
        let mut n: std::os::raw::c_uint = 0;
        ffi::poppler_page_get_text_layout(ptr, &mut rects, &mut n);
        let rects_sl: &[ffi::PopplerRectangle] =
            if rects.is_null() { &[] } else { std::slice::from_raw_parts(rects, n as usize) };

        let list = ffi::poppler_page_get_text_attributes(ptr);
        let mut attrs = Vec::new();
        let mut l = list;
        while !l.is_null() {
            let a = (*l).data as *const ffi::PopplerTextAttributes;
            if !a.is_null() {
                let a = &*a;
                let font = if a.font_name.is_null() { String::new() } else { CStr::from_ptr(a.font_name).to_string_lossy().into_owned() };
                attrs.push(Attr { start: a.start_index.max(0) as usize, end: a.end_index.max(0) as usize, size: a.font_size, style: style_of(&font) });
            }
            l = (*l).next;
        }
        ffi::poppler_page_free_text_attributes(list);

        let mut ai = 0;
        for (i, (c, r)) in text.chars().zip(rects_sl.iter()).enumerate() {
            while ai + 1 < attrs.len() && attrs[ai].end < i {
                ai += 1;
            }
            let (size, style) = attrs.get(ai).map_or(((r.y2 - r.y1).abs(), Style::default()), |a| (a.size, a.style));
            // Rectangles reach from ascender to descender; the baseline sits about 0.22 em above the bottom.
            let base_down = r.y2 - 0.22 * size;
            out.push(Glyph { c, x: r.x1, y: h - base_down, w: (r.x2 - r.x1).max(0.0), size, style, top: h - r.y1.min(r.y2), bot: h - r.y1.max(r.y2) });
        }
        if !rects.is_null() {
            glib::ffi::g_free(rects as *mut _);
        }
    }
    drop_rotated(out)
}

/// Sideways text (the arXiv stamp in the margin, rotated axis labels) is a run of characters
/// stacked above one another; it can't be read as a line, so it is left out.
fn drop_rotated(gs: Vec<Glyph>) -> Vec<Glyph> {
    // Upright characters are taller than wide; a rotated one's box is a thin slice across the line.
    let sideways = |g: &Glyph| !g.c.is_whitespace() && (g.top - g.bot) > 1.0 && g.w > 1.3 * (g.top - g.bot);
    let mut keep = vec![true; gs.len()];
    // (x, size, lowest y, highest y) of each sideways run
    let mut runs: Vec<(f64, f64, f64, f64)> = vec![];
    let mut i = 0;
    while i < gs.len() {
        if !sideways(&gs[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut n = 0;
        while j < gs.len() && (sideways(&gs[j]) || gs[j].c.is_whitespace()) {
            n += !gs[j].c.is_whitespace() as usize;
            j += 1;
        }
        if n >= 5 {
            keep[i..j].iter_mut().for_each(|k| *k = false);
            let ys = gs[i..j].iter().filter(|g| !g.c.is_whitespace()).map(|g| g.y);
            let (lo, hi) = ys.fold((f64::MAX, f64::MIN), |(l, h), y| (l.min(y), h.max(y)));
            runs.push((gs[i].x, gs[i].size, lo, hi));
        }
        i = j.max(i + 1);
    }
    // The rest of the same column of sideways characters (their boxes aren't all thin).
    for (g, k) in gs.iter().zip(keep.iter_mut()) {
        if runs.iter().any(|r| (g.x - r.0).abs() < 1.0 && (g.size - r.1).abs() < 1.0 && g.y > r.2 - 2.5 * r.1 && g.y < r.3 + 2.5 * r.1) {
            *k = false;
        }
    }
    gs.into_iter().zip(keep).filter(|(_, k)| *k).map(|(g, _)| g).collect()
}

pub struct OutlineItem {
    pub level: u32,
    pub title: String,
    pub page: i32,
}

/// The document's table of contents (up to four levels).
pub fn outline(doc: &poppler::Document) -> Vec<OutlineItem> {
    let dptr: *mut ffi::PopplerDocument = doc.to_glib_none().0;
    let mut out = Vec::new();
    unsafe fn walk(dptr: *mut ffi::PopplerDocument, it: *mut ffi::PopplerIndexIter, level: u32, out: &mut Vec<OutlineItem>) {
        unsafe {
            if it.is_null() {
                return;
            }
            loop {
                let act = ffi::poppler_index_iter_get_action(it);
                if !act.is_null() {
                    if (*act).type_ == ffi::POPPLER_ACTION_GOTO_DEST {
                        let g = (*act).goto_dest;
                        let title = if g.title.is_null() { String::new() } else { CStr::from_ptr(g.title).to_string_lossy().trim().to_string() };
                        let mut page = -1;
                        if !g.dest.is_null() {
                            let d = &*g.dest;
                            if d.type_ == ffi::POPPLER_DEST_NAMED && !d.named_dest.is_null() {
                                let nd = ffi::poppler_document_find_dest(dptr, d.named_dest);
                                if !nd.is_null() {
                                    page = (*nd).page_num;
                                    ffi::poppler_dest_free(nd);
                                }
                            } else {
                                page = d.page_num;
                            }
                        }
                        if !title.is_empty() && page > 0 {
                            out.push(OutlineItem { level, title, page });
                        }
                    }
                    ffi::poppler_action_free(act);
                }
                if level < 3 {
                    let child = ffi::poppler_index_iter_get_child(it);
                    if !child.is_null() {
                        walk(dptr, child, level + 1, out);
                        ffi::poppler_index_iter_free(child);
                    }
                }
                if ffi::poppler_index_iter_next(it) == 0 {
                    break;
                }
            }
        }
    }
    unsafe {
        let it = ffi::poppler_index_iter_new(dptr);
        if !it.is_null() {
            walk(dptr, it, 0, &mut out);
            ffi::poppler_index_iter_free(it);
        }
    }
    out
}

/// A character of a formula to draw as text (page points, y upwards).
#[derive(Clone, Debug)]
pub struct DrawGlyph {
    pub c: char,
    /// Combining marks that go on top of `c` (ŷ comes as y + U+0302).
    pub marks: String,
    pub x: f64,
    pub w: f64,
    /// Baseline.
    pub y: f64,
    pub size: f64,
    pub italic: bool,
    pub bold: bool,
    /// Big delimiters and operators: drawn stretched over this ink span (top, bottom).
    pub stretch: Option<(f64, f64)>,
    /// The character's ink in the PDF (top, bottom): symbols are centred on it.
    pub ink: Option<(f64, f64)>,
}

/// A display formula drawn as text: characters plus rules (fraction bars: x0, y0, x1, y1).
#[derive(Clone, Debug)]
pub struct Formula {
    pub glyphs: Vec<DrawGlyph>,
    pub rules: Vec<[f64; 4]>,
}

/// Unicode for the bracket pieces fonts put in the private use area (Adobe Symbol layout).
pub fn unpua(c: char) -> char {
    match c as u32 {
        0xF8EB => '⎛', 0xF8EC => '⎜', 0xF8ED => '⎝', 0xF8EE => '⎡', 0xF8EF => '⎢', 0xF8F0 => '⎣',
        0xF8F1 => '⎧', 0xF8F2 => '⎨', 0xF8F3 => '⎩', 0xF8F4 => '⎪', 0xF8F6 => '⎞', 0xF8F7 => '⎟',
        0xF8F8 => '⎠', 0xF8F9 => '⎤', 0xF8FA => '⎥', 0xF8FB => '⎦', 0xF8FC => '⎫', 0xF8FD => '⎬',
        0xF8FE => '⎭', 0xF8E5 => '⎷',
        _ => c,
    }
}

/// A rendered, trimmed and recoloured figure (BGRA premultiplied, opaque).
pub struct FigImage {
    pub w: i32,
    pub h: i32,
    pub stride: usize,
    pub data: Vec<u8>,
}

/// Renders pages for figures, keeping the last rendered page so several figures on one page
/// cost one render.
pub struct FigRenderer {
    doc: poppler::Document,
    /// [0]: the page at 1 px/pt for finding a figure's ink; [1]: the page at the output zoom.
    cached: [Option<(i32, f64, cairo::ImageSurface)>; 2],
}

const BASE: [f64; 3] = [30.0, 30.0, 46.0];
const TEXT: [f64; 3] = [205.0, 214.0, 244.0];

impl FigRenderer {
    pub fn new(doc: poppler::Document) -> Self {
        FigRenderer { doc, cached: [None, None] }
    }

    fn surface(&mut self, slot: usize, n: i32, zoom: f64) -> Option<&mut cairo::ImageSurface> {
        if !matches!(&self.cached[slot], Some((cn, cz, _)) if *cn == n && (*cz - zoom).abs() < 1e-6) {
            let page = self.doc.page(n - 1)?;
            let (pw, ph) = page.size();
            let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, (pw * zoom).ceil() as i32, (ph * zoom).ceil() as i32).ok()?;
            {
                let cr = cairo::Context::new(&surf).ok()?;
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.paint().ok()?;
                cr.scale(zoom, zoom);
                page.render(&cr);
            }
            surf.flush();
            self.cached[slot] = Some((n, zoom, surf));
        }
        self.cached[slot].as_mut().map(|(_, _, s)| s)
    }

    /// Is the band (as for `render`) only text and thin horizontal rules, i.e. a formula that
    /// can be drawn as text? Returns the rules (x0, y0, x1, y1 in page points, y upwards).
    #[allow(clippy::too_many_arguments)]
    pub fn formula(&mut self, n: i32, top: f64, bot: f64, left: f64, right: f64, glyphs: &[MathGlyph]) -> Option<Formula> {
        if glyphs.iter().filter(|g| !g.text).count() < 3 || top - bot > 160.0 {
            return None;
        }
        // Brackets built from pieces (cases, matrices) and overlay marks (≠ as = + U+0338) don't
        // come out well as text: keep those as images.
        let pieces = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c) || ('\u{239B}'..='\u{23AD}').contains(&c) || c == '\u{338}';
        // (Also the extension font's delimiters, which come through as control characters.)
        if glyphs.iter().any(|g| !g.text && (pieces(g.c) || g.c.is_control() || (g.ext && !"PQRSTVWXYZ[\\^_`a".contains(g.c)))) {
            return None;
        }
        let page = self.doc.page(n - 1)?;
        let ph = page.size().1;
        // The band at 4 px per point, for placing characters precisely (a margin of an em
        // around it: Poppler's boxes can be off by that much).
        const HI: f64 = 4.0;
        let (hx0, hy0) = (left - 12.0, ph - top - 12.0);
        let mut hi = cairo::ImageSurface::create(cairo::Format::Rgb24, ((right - left + 24.0) * HI) as i32, ((top - bot + 24.0) * HI) as i32).ok()?;
        {
            let cr = cairo::Context::new(&hi).ok()?;
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.paint().ok()?;
            cr.scale(HI, HI);
            cr.translate(-hx0, -hy0);
            page.render(&cr);
        }
        hi.flush();
        let (hw, hh, hst) = (hi.width() as usize, hi.height() as usize, hi.stride() as usize);
        let hdata = hi.data().ok()?.to_vec();
        let surf = self.surface(0, n, 1.0)?;
        let (sw, sh, st) = (surf.width() as usize, surf.height() as usize, surf.stride() as usize);
        let data = surf.data().ok()?;
        let y0 = ((ph - top - 1.0).max(0.0) as usize).min(sh);
        let y1 = ((ph - bot + 1.0).max(0.0) as usize).min(sh);
        let (cx0, cx1) = ((left.max(0.0) as usize).min(sw), (right.ceil() as usize).min(sw));
        let (w, h) = (cx1.saturating_sub(cx0), y1.saturating_sub(y0));
        if w == 0 || h == 0 {
            return None;
        }
        let dark = |x: usize, y: usize| {
            let p = &data[(y0 + y) * st + (cx0 + x) * 4..(y0 + y) * st + (cx0 + x) * 4 + 3];
            p[0] < 160 || p[1] < 160 || p[2] < 160
        };
        let size = glyphs.iter().map(|g| g.size).fold(0.0, f64::max).max(5.0);
        // 1. Rules (fraction bars, overlines): long, thin, with blank rows above and below.
        let min_len = (size * 1.15).round() as usize;
        let mut spans: Vec<(usize, usize, usize)> = vec![]; // (y, x0, x1)
        for y in 0..h {
            let mut x = 0;
            while x < w {
                if dark(x, y) {
                    let s = x;
                    while x < w && dark(x, y) {
                        x += 1;
                    }
                    if x - s >= min_len {
                        spans.push((y, s, x));
                    }
                } else {
                    x += 1;
                }
            }
        }
        let mut groups: Vec<[usize; 4]> = vec![]; // x0, y0, x1, y1
        for (y, a, b) in spans {
            match groups.iter_mut().find(|r| r[3] == y && (r[0] as i64 - a as i64).abs() <= 1 && (r[2] as i64 - b as i64).abs() <= 1) {
                Some(r) => r[3] = y + 1,
                None => groups.push([a, y, b, y + 1]),
            }
        }
        let blank_row = |y: usize, a: usize, b: usize| (a..b).filter(|&x| dark(x, y)).count() * 3 < b - a;
        let rules: Vec<[usize; 4]> = groups
            .into_iter()
            .filter(|r| r[3] - r[1] <= 3 && (r[1] == 0 || blank_row(r[1] - 1, r[0], r[2])) && (r[3] >= h || blank_row(r[3], r[0], r[2])))
            .collect();
        // 2. Everything else must be inside a character's box.
        let mut covered = vec![false; w * h];
        let mut cover = |x0: f64, x1: f64, ya: f64, yb: f64| {
            let gx0 = (x0.floor().max(0.0) as usize).clamp(cx0, cx1) - cx0;
            let gx1 = (x1.ceil().max(0.0) as usize).clamp(cx0, cx1) - cx0;
            let gy0 = (ya.floor().max(0.0) as usize).clamp(y0, y1) - y0;
            let gy1 = (yb.ceil().max(0.0) as usize).clamp(y0, y1) - y0;
            for y in gy0..gy1 {
                covered[y * w + gx0..y * w + gx1].iter_mut().for_each(|c| *c = true);
            }
        };
        for g in glyphs {
            cover(g.x - 1.0, g.x + g.w.max(g.size * 0.3) + 1.0, ph - g.top - 0.5, ph - g.bot + 0.5);
        }
        for r in &rules {
            cover((cx0 + r[0]) as f64 - 1.0, (cx0 + r[2]) as f64 + 1.0, (y0 + r[1]) as f64 - 1.0, (y0 + r[3]) as f64 + 1.0);
        }
        let other = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| !covered[y * w + x] && dark(x, y)).count();
        if std::env::var("CTP_FORMULA").is_ok_and(|v| v == format!("{n}:{top:.0}")) {
            let mut img = String::from("P2\n");
            img += &format!("{w} {h}\n255\n");
            for y in 0..h {
                for x in 0..w {
                    img += if !dark(x, y) { "255 " } else if covered[y * w + x] { "160 " } else { "0 " };
                }
                img += "\n";
            }
            let _ = std::fs::write("/tmp/claude-1000/s/927761378050/scratchpad/uncov.pgm", img);
            for g in glyphs.iter() {
                eprintln!("{:?} x {:.1} w {:.1} y {:.1} top {:.1} bot {:.1} size {:.1}", g.c, g.x, g.w, g.y, g.top, g.bot, g.size);
            }
        }
        if std::env::var_os("CTP_FORMULA").is_some() {
            eprintln!("formula check {n} {top:.0}: other {other} rules {}", rules.len());
        }
        if other > 10 {
            return None;
        }
        let rule_px: Vec<[usize; 4]> = rules.iter().map(|r| [cx0 + r[0], y0 + r[1], cx0 + r[2], y0 + r[3]]).collect();
        let rules: Vec<[f64; 4]> = rules.iter().map(|r| [(cx0 + r[0]) as f64, ph - (y0 + r[3]) as f64, (cx0 + r[2]) as f64, ph - (y0 + r[1]) as f64]).collect();
        // Where each character's ink really is (Poppler's boxes are per word, so a letter next
        // to a big brace gets the brace's box).
        // (arguments in page points, x right and y down; result: top and bottom, y up)
        // Runs of inked rows (top, bottom in page points, y up) in a column range; gaps up to
        // `join` points are bridged.
        let ink_runs = |gx0: f64, gx1: f64, ya: f64, yb: f64, join: f64| -> Vec<(f64, f64)> {
            let px = |v: f64, o: f64, lim: usize| (((v - o) * HI).max(0.0) as usize).min(lim);
            let xa = px(gx0, hx0, hw);
            let xb = px(gx1, hx0, hw).max(xa + 1).min(hw);
            let (ra, rb) = (px(ya, hy0, hh), px(yb, hy0, hh));
            let on_rule = |x: usize, y: usize| {
                let (xp, yp) = (hx0 + x as f64 / HI, hy0 + y as f64 / HI);
                rule_px.iter().any(|r| xp + 0.5 >= r[0] as f64 && xp <= r[2] as f64 + 0.5 && yp + 0.5 >= r[1] as f64 && yp <= r[3] as f64 + 0.5)
            };
            let rows: Vec<usize> = (ra..rb)
                .filter(|&y| (xa..xb).any(|x| {
                    let p = &hdata[y * hst + x * 4..y * hst + x * 4 + 3];
                    (p[0] < 200 || p[1] < 200 || p[2] < 200) && !on_rule(x, y)
                }))
                .collect();
            let gap = (join * HI).max(1.0) as usize;
            let mut runs = vec![];
            let mut k = 0;
            while k < rows.len() {
                let mut e = k;
                while e + 1 < rows.len() && rows[e + 1] <= rows[e] + gap {
                    e += 1;
                }
                runs.push((ph - (hy0 + rows[k] as f64 / HI), ph - (hy0 + (rows[e] as f64 + 1.0) / HI)));
                k = e + 1;
            }
            runs
        };
        let stretchy = |c: char| "()[]{}|‖⟨⟩∑∏∐∫∮√⌈⌉⌊⌋".contains(c) || ('\u{F8E5}'..='\u{F8FE}').contains(&c) || ('\u{239B}'..='\u{23AD}').contains(&c);
        let descends = |c: char| "gjpqyβγζημξρφχψ,;".contains(c);
        let glyphs = glyphs
            .iter()
            .filter(|g| !g.text)
            .map(|g| {
                let shrink = g.w * 0.2;
                // Symbols whose box is off (they share a word with a big delimiter) are looked for
                // a little further out.
                let (xa, xb) = (g.x + shrink, g.x + g.w - shrink);
                let measured = if stretchy(g.c) {
                    // A big operator's body is its longest run (its limits are separate runs).
                    ink_runs(xa, xb, ph - g.top - 0.3, ph - g.bot + 0.3, if "∑∏∐".contains(g.c) { 0.0 } else { 0.5 }).into_iter().max_by(|a, b| (a.0 - a.1).total_cmp(&(b.0 - b.1)))
                } else if g.c.is_alphanumeric() {
                    let r = ink_runs(xa, xb, ph - g.top - 0.3, ph - g.bot + 0.3, 0.5);
                    (!r.is_empty()).then(|| (r.iter().map(|r| r.0).fold(f64::MIN, f64::max), r.iter().map(|r| r.1).fold(f64::MAX, f64::min)))
                } else {
                    let union = |r: Vec<(f64, f64)>| (!r.is_empty()).then(|| (r.iter().map(|r| r.0).fold(f64::MIN, f64::max), r.iter().map(|r| r.1).fold(f64::MAX, f64::min)));
                    let tall = g.top - g.bot > g.size * 1.35;
                    let in_box = ink_runs(xa, xb, ph - g.top - 0.3, ph - g.bot + 0.3, 0.25 * g.size);
                    if !tall && !in_box.is_empty() {
                        union(in_box)
                    } else {
                        // The box is off (shared with a big delimiter) or empty: take the run
                        // nearest to where the letters around it put this symbol.
                        let near = glyphs.iter().filter(|o| !o.text && o.c.is_alphanumeric() && o.top - o.bot <= o.size * 1.35 && (o.x - g.x).abs() < g.size * 3.0 && (o.size - g.size).abs() < 1.0)
                            .min_by(|a, b| (a.x - g.x).abs().total_cmp(&(b.x - g.x).abs()))
                            .map_or(g.y, |o| o.y);
                        let aim = near + if ".,;:".contains(g.c) { 0.05 } else { 0.27 } * g.size;
                        let runs = if in_box.is_empty() { ink_runs(xa, xb, ph - g.top - g.size, ph - g.bot + g.size, 0.25 * g.size) } else { in_box };
                        runs.into_iter().min_by(|a, b| ((a.0 + a.1) / 2.0 - aim).abs().total_cmp(&((b.0 + b.1) / 2.0 - aim).abs()))
                    }
                };
                // The extension font's big operators come through as letters.
                let c = if g.ext {
                    match g.c {
                        'P' | 'X' => '∑',
                        'Q' | 'Y' => '∏',
                        'R' | 'Z' => '∫',
                        'S' | '[' => '⋃',
                        'T' | '\\' => '⋂',
                        'V' | '^' => '⋀',
                        'W' | '_' => '⋁',
                        '`' | 'a' => '∐',
                        c => c,
                    }
                } else {
                    g.c
                };
                let g = &MathGlyph { c, ..g.clone() };
                let mut d = DrawGlyph { c: g.c, marks: String::new(), x: g.x, w: g.w, y: g.y, size: g.size, italic: g.italic, bold: g.bold, stretch: None, ink: None };
                if let Some((it, ib)) = measured {
                    if stretchy(g.c) && it - ib > g.size * 1.1 {
                        d.stretch = Some((it, ib));
                    } else {
                        d.ink = Some((it, ib));
                        if g.c.is_alphanumeric() && !descends(g.c) {
                            d.y = ib;
                        }
                    }
                }
                d
            })
            .fold(Vec::<DrawGlyph>::new(), |mut out, d| {
                let mark = ('\u{300}'..='\u{36F}').contains(&d.c);
                match out.last_mut() {
                    Some(p) if mark && (d.x - (p.x + p.w)).abs() < 1.5 => {
                        p.marks.push(d.c);
                        p.w += d.w;
                        p.ink = match (p.ink, d.ink) {
                            (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.min(b.1))),
                            (a, b) => a.or(b),
                        };
                    }
                    _ => out.push(d),
                }
                out
            });
        // A big operator's limits can touch it: keep its extent clear of smaller glyphs' ink.
        let mut glyphs = glyphs;
        let smalls: Vec<DrawGlyph> = glyphs.iter().filter(|d| d.stretch.is_none()).cloned().collect();
        for d in glyphs.iter_mut().filter(|d| "∑∏∐".contains(d.c)) {
            if let Some((mut t, mut b)) = d.stretch {
                let mid = (t + b) / 2.0;
                for o in smalls.iter().filter(|o| o.size < d.size * 0.9 && o.x < d.x + d.w && o.x + o.w > d.x) {
                    if let Some((ot, ob)) = o.ink {
                        if ot < mid && ot > b { b = b.max(ot + 0.5); }
                        if ob > mid && ob < t { t = t.min(ob - 0.5); }
                    }
                }
                d.stretch = Some((t, b));
            }
        }
        Some(Formula { rules, glyphs })
    }

    /// Cut a figure out of page `n` (1-based): the inked part of the band between `top` and
    /// `bot`, `left` and `right` (PDF points, y measured upwards). It is drawn at `scale` logical
    /// pixels per point, smaller if it would be wider than `max_w` logical pixels; `dev` is the
    /// screen's scale factor. Returns None when the band has no ink.
    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, n: i32, top: f64, bot: f64, left: f64, right: f64, scale: f64, max_w: f64, dev: f64) -> Option<FigImage> {
        let ph = self.doc.page(n - 1)?.size().1;
        // 1. Where is the ink? (at 1 px per point)
        let (ix0, ix1, iy0, iy1) = {
            let surf = self.surface(0, n, 1.0)?;
            let (sw, sh, st) = (surf.width() as usize, surf.height() as usize, surf.stride() as usize);
            let data = surf.data().ok()?;
            let y0 = ((ph - top).max(0.0) as usize).min(sh);
            let y1 = ((ph - bot - 1.5).max(0.0) as usize).min(sh);
            let (cx0, cx1) = ((left.max(0.0) as usize).min(sw), (right.ceil() as usize).min(sw));
            let (mut x0, mut x1, mut r0, mut r1) = (usize::MAX, 0, usize::MAX, 0);
            let inked = |y: usize| {
                let row = &data[y * st..y * st + sw * 4];
                (cx0..cx1).any(|x| row[x * 4] < 235 || row[x * 4 + 1] < 235 || row[x * 4 + 2] < 235)
            };
            // Ink touching the band's top edge and cut off by a gap is the descenders of the
            // text line above: start below it.
            let mut y_start = y0;
            if (y0..(y0 + 4).min(y1)).any(inked) {
                let mut y = y0;
                while y < y1 && y < y0 + 6 && inked(y) {
                    y += 1;
                }
                let gap_end = (y..y1).find(|&yy| inked(yy)).unwrap_or(y1);
                if gap_end >= y + 2 && y < y0 + 6 {
                    y_start = gap_end;
                }
            }
            for y in y_start..y1 {
                let row = &data[y * st..y * st + sw * 4];
                for x in cx0..cx1 {
                    let p = &row[x * 4..x * 4 + 3];
                    if p[0] < 235 || p[1] < 235 || p[2] < 235 {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        r0 = r0.min(y);
                        r1 = r1.max(y);
                    }
                }
            }
            if x0 > x1 {
                return None;
            }
            (x0 as f64 - 4.0, x1 as f64 + 5.0, r0 as f64 - 3.0, r1 as f64 + 4.0)
        };
        // 2. Render at the output size and cut it out.
        let s = scale.min(max_w / (ix1 - ix0)).max(0.25);
        let zoom = s * dev;
        let surf = self.surface(1, n, zoom)?;
        let (sw, sh, sstride) = (surf.width() as usize, surf.height() as usize, surf.stride() as usize);
        let px = |v: f64, lim: usize| ((v * zoom).max(0.0) as usize).min(lim);
        let (x0, x1, y0, y1) = (px(ix0, sw - 1), px(ix1, sw - 1), px(iy0, sh), px(iy1, sh));
        if y1 <= y0 + 1 || x1 <= x0 {
            return None;
        }
        let data = surf.data().ok()?;
        let (w, h) = (x1 - x0 + 1, y1 - y0);
        let stride = w * 4;
        let mut out = vec![0u8; stride * h];
        for y in 0..h {
            let src = &data[(y0 + y) * sstride + x0 * 4..(y0 + y) * sstride + (x1 + 1) * 4];
            let dst = &mut out[y * stride..(y + 1) * stride];
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                // Cairo RGB24 is B,G,R,x in memory. Flip lightness onto base→text, keep colour.
                let rgb = [s[2] as f64, s[1] as f64, s[0] as f64];
                let l = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]) / 255.0;
                let inv = 1.0 - l;
                for c in 0..3 {
                    let v = BASE[c] + (TEXT[c] - BASE[c]) * inv + (rgb[c] - l * 255.0) * 0.85;
                    d[2 - c] = v.clamp(0.0, 255.0) as u8;
                }
                d[3] = 255;
            }
        }
        Some(FigImage { w: w as i32, h: h as i32, stride, data: out })
    }
}
