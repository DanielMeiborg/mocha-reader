//! `mocha-reader --emit file.pdf`: streams the reflowed document as JSON lines for the Nautilus
//! (Sushi) preview plugin, and renders figures on request.
//!
//! stdout: {"t":"meta","pages":N,"title":…}
//!         {"t":"outline","items":[{"level":0,"title":…,"page":N}]}
//!         {"t":"page","n":k,"w":width_pt,"b":[{"k":"p"|"h1"|"h2"|"h3"|"cap"|"fn","m":markup}|{"k":"fig","top":…,"bot":…}]}
//!         {"t":"fig","id":…,"path":…,"w":…,"h":…,"stride":…}   (raw BGRA premultiplied; the reader deletes it)
//! stdin:  fig <id> <page> <top> <bot> <x0> <x1> <scale px/pt> <max width px> <device scale>

use crate::layout::{self, Kind};
use serde_json::json;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

fn say(out: &Mutex<std::io::Stdout>, v: serde_json::Value) {
    let mut o = out.lock().unwrap();
    if writeln!(o, "{v}").and_then(|_| o.flush()).is_err() {
        std::process::exit(0); // the preview went away
    }
}

fn page_json(n: i32, p: &layout::Page) -> serde_json::Value {
    let b: Vec<_> = p.blocks.iter().map(|b| match b.kind {
        Kind::Fig => json!({"k": "fig", "top": b.top, "bot": b.bot, "x0": b.x0, "x1": b.x1}),
        Kind::Toc(d) => json!({"k": format!("toc{d}"), "m": layout::markup(&b.runs), "num": b.aside, "bold": b.indent}),
        Kind::Code => json!({"k": "code", "m": gtk::glib::markup_escape_text(&b.text()).to_string()}),
        k => json!({"k": match k { Kind::H(1) => "h1", Kind::H(2) => "h2", Kind::H(_) => "h3", Kind::Cap => "cap", Kind::Fn => "fn", Kind::Ex => "ex", Kind::P if b.quote => "quote", _ => "p" },
                    "m": layout::markup(&b.runs)}),
    }).collect();
    json!({"t": "page", "n": n, "w": p.width, "body": p.body, "b": b})
}

pub fn run(path: &str) -> i32 {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let doc = match crate::pdf::open(path) {
        Ok(d) => d,
        Err(e) => {
            say(&out, json!({"t": "error", "message": e}));
            return 1;
        }
    };
    let n = doc.n_pages();
    say(&out, json!({"t": "meta", "pages": n, "title": doc.title().map(|t| t.to_string()).unwrap_or_default()}));
    {
        let items: Vec<_> = crate::pdf::outline(&doc).iter().map(|o| json!({"level": o.level, "title": o.title, "page": o.page})).collect();
        say(&out, json!({"t": "outline", "items": items}));
    }

    // Figures: a second document instance on its own thread, so requests are served while text streams.
    let dir = gtk::glib::user_runtime_dir().join("mocha-reader");
    let _ = std::fs::create_dir_all(&dir);
    let figs = {
        let out = out.clone();
        let path = path.to_string();
        std::thread::spawn(move || {
            let Ok(doc) = crate::pdf::open(&path) else { return };
            let mut r = crate::pdf::FigRenderer::new(doc);
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() != 10 || f[0] != "fig" {
                    continue;
                }
                let (id, pg) = (f[1].to_string(), f[2].parse().unwrap_or(1));
                let num = |i: usize| f[i].parse::<f64>().unwrap_or(0.0);
                match r.render(pg, num(3), num(4), num(5), num(6), num(7).max(0.1), num(8).max(50.0), num(9).max(1.0)) {
                    Some(img) => {
                        let file = dir.join(format!("fig-{}-{id}.bgra", std::process::id()));
                        if std::fs::write(&file, &img.data).is_ok() {
                            say(&out, json!({"t": "fig", "id": id, "path": file, "w": img.w, "h": img.h, "stride": img.stride}));
                        }
                    }
                    None => say(&out, json!({"t": "fig", "id": id})),
                }
            }
        })
    };

    let mut held: Option<(i32, layout::Page)> = None;
    let no_outline = crate::pdf::outline(&doc).is_empty();
    let mut heads: Vec<(i32, Vec<(u8, String)>)> = vec![];
    for k in 1..=n {
        let Some(page) = doc.page(k - 1) else { continue };
        let mut p = layout::page(&page);
        heads.push((k, layout::page_headings(&p)));
        if let Some((hk, mut hp)) = held.take() {
            layout::merge(&mut hp, &mut p);
            say(&out, page_json(hk, &hp));
        }
        held = Some((k, p));
    }
    if let Some((hk, hp)) = held {
        say(&out, page_json(hk, &hp));
    }
    if no_outline {
        // No outline in the file: the contents come from the headings, once all pages are read.
        let items: Vec<_> = layout::headings_outline(&heads).iter().map(|o| json!({"level": o.level, "title": o.title, "page": o.page})).collect();
        say(&out, json!({"t": "outline", "items": items}));
    }
    say(&out, json!({"t": "done"}));
    let _ = figs.join(); // keep serving figures until the preview closes stdin
    0
}

/// `mocha-reader --dump file.pdf [first [last]]`: the reflowed text, for checking the layout.
pub fn dump(path: &str, first: i32, last: i32) -> i32 {
    let doc = match crate::pdf::open(path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let t = std::time::Instant::now();
    let last = last.min(doc.n_pages());
    let mut fr = crate::pdf::FigRenderer::new(crate::pdf::open(path).unwrap());
    for k in first..=last {
        let Some(page) = doc.page(k - 1) else { continue };
        let p = layout::page(&page);
        println!("──── p. {k}");
        for b in &p.blocks {
            match b.kind {
                Kind::Fig => {
                    let f = fr.formula(k, b.top, b.bot, b.x0, b.x1, &b.glyphs);
                    let text: String = b.glyphs.iter().filter(|g| !g.text).map(|g| g.c).collect();
                    match f {
                        Some(r) => println!("[formula {:.0}–{:.0}, {} rules, {} stretched] {}", b.bot, b.top, r.rules.len(), r.glyphs.iter().filter(|g| g.stretch.is_some()).count(), text.chars().take(60).collect::<String>()),
                        None => println!("[figure {:.0}–{:.0}] ({} glyphs)", b.bot, b.top, b.glyphs.len()),
                    }
                }
                k => println!("{:?}{}: {}{}\n", k, if b.indent { " (indent)" } else { "" }, b.text(), if b.aside.is_empty() { String::new() } else { format!("  →{}", b.aside) }),
            }
        }
    }
    eprintln!("{} pages in {:?}", last - first + 1, t.elapsed());
    0
}

/// `mocha-reader --formulas file.pdf page out.png`: the page's formulas drawn as text (testing).
pub fn formulas(path: &str, n: i32, out: &str) -> i32 {
    let doc = crate::pdf::open(path).unwrap();
    let p = layout::page(&doc.page(n - 1).unwrap());
    let mut fr = crate::pdf::FigRenderer::new(crate::pdf::open(path).unwrap());
    let views: Vec<_> = p.blocks.iter().filter(|b| b.kind == Kind::Fig)
        .filter_map(|b| fr.formula(n, b.top, b.bot, b.x0, b.x1, &b.glyphs))
        .inspect(|f| if std::env::var_os("MOCHA_GLYPHS").is_some() { for g in &f.glyphs { eprintln!("{:?} x{:.1} w{:.1} y{:.1} s{:.1} ink{:?} st{:?}", g.c, g.x, g.w, g.y, g.size, g.ink, g.stretch) } })
        .map(crate::app::FormulaView::new).collect();
    let s = 1.9;
    let w = views.iter().map(|v| v.w).fold(100.0, f64::max) * s;
    let h: f64 = views.iter().map(|v| v.h * s + 10.0).sum::<f64>() + 10.0;
    let mut surf = gtk::cairo::ImageSurface::create(gtk::cairo::Format::Rgb24, w as i32, h as i32).unwrap();
    let cr = gtk::cairo::Context::new(&surf).unwrap();
    cr.set_source_rgb(30.0 / 255.0, 30.0 / 255.0, 46.0 / 255.0);
    cr.paint().unwrap();
    let fam = crate::app::math_family(0);
    let mut y = 10.0;
    for v in &views {
        v.scale.set(s);
        cr.save().unwrap();
        cr.translate(0.0, y);
        crate::app::draw_formula(&cr, v, &fam);
        cr.restore().unwrap();
        y += v.h * s + 10.0;
    }
    drop(cr);
    surf.flush();
    let (sw, sh, st) = (surf.width() as usize, surf.height() as usize, surf.stride() as usize);
    let data = surf.data().unwrap();
    let mut ppm = format!("P6\n{sw} {sh}\n255\n").into_bytes();
    for y in 0..sh {
        for x in 0..sw {
            let p = &data[y * st + x * 4..y * st + x * 4 + 3];
            ppm.extend([p[2], p[1], p[0]]);
        }
    }
    std::fs::write(out, ppm).unwrap();
    eprintln!("{} formulas", views.len());
    0
}
