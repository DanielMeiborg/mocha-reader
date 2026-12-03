//! Rebuilds readable text from positioned glyphs: lines → blocks (headings, paragraphs,
//! captions, footnotes, figures). A port of the heuristics in catppuccin-dark/pdftext.js.

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub mono: bool,
    pub bold: bool,
    pub italic: bool,
    /// Subscript / superscript (set from the position, not the font).
    pub sub: bool,
    pub sup: bool,
    /// TeX's math extension font (big operators and delimiters, under letter codes).
    pub ext: bool,
}

pub struct Glyph {
    pub c: char,
    pub x: f64,
    /// Baseline, measured upwards from the bottom of the page.
    pub y: f64,
    pub w: f64,
    pub size: f64,
    pub style: Style,
    /// Poppler's box for the character (top and bottom, measured upwards).
    pub top: f64,
    pub bot: f64,
}

/// A character inside a figure, kept so formulas can be drawn as text (page coordinates,
/// baseline measured upwards).
#[derive(Clone, Debug)]
pub struct MathGlyph {
    pub c: char,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub size: f64,
    pub italic: bool,
    pub bold: bool,
    pub ext: bool,
    pub top: f64,
    pub bot: f64,
    /// Belongs to a line shown as text: its ink is accounted for, but it isn't drawn.
    pub text: bool,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub t: String,
    pub st: Style,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    P,
    H(u8),
    Cap,
    Fn,
    Fig,
    /// A numbered example sentence: "(1.2) It was difficult…".
    Ex,
    /// Monospaced lines (code, pseudo-code); runs keep line breaks and indentation.
    Code,
    /// A line of a printed table of contents, with its nesting depth; `aside` holds the page.
    Toc(u8),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: Kind,
    pub runs: Vec<Run>,
    /// Vertical extent on the page (PDF points, measured upwards); used to crop figures.
    pub top: f64,
    pub bot: f64,
    pub indent: bool,
    /// A paragraph set in from the margin on every line (a definition or list item).
    pub quote: bool,
    /// Column of the page it came from (0 = full width).
    pub col: u8,
    /// Font size of the first line.
    pub size: f64,
    /// Horizontal extent for figures (the column they sit in).
    pub x0: f64,
    pub x1: f64,
    /// Page number of a table-of-contents line.
    pub aside: String,
    /// Characters inside a figure (to draw a formula as text).
    pub glyphs: Vec<MathGlyph>,
    lines: u32,
    /// Code lines with their x position (turned into indented runs at the end).
    raw: Vec<(f64, f64, Vec<Run>)>,
}

impl Block {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.t.as_str()).collect()
    }
    fn new(kind: Kind, l: &Line) -> Block {
        Block { kind, runs: l.runs.clone(), top: l.y + l.size, bot: l.y, indent: false, quote: false, col: l.col, size: l.size, x0: l.x0, x1: l.x1, aside: String::new(), glyphs: vec![], lines: 1, raw: vec![] }
    }
    fn fig(top: f64, bot: f64, (x0, x1): (f64, f64)) -> Block {
        Block { kind: Kind::Fig, runs: vec![], top, bot, indent: false, quote: false, col: 0, size: 0.0, x0, x1, aside: String::new(), glyphs: vec![], lines: 0, raw: vec![] }
    }
}

pub struct Page {
    pub blocks: Vec<Block>,
    pub width: f64,
    /// Body text size in points (figures are scaled so their text matches the reading size).
    pub body: f64,
}

// ---- 1. glyphs → lines ------------------------------------------------------------------
#[derive(Clone)]
struct Line {
    y: f64,
    x0: f64,
    x1: f64,
    size: f64,
    runs: Vec<Run>,
    text: String,
    end: Option<f64>,
    row: bool,
    /// 0 = full width (or a one-column page), 1 = left column, 2 = right column.
    col: u8,
    /// Size of the last glyph added.
    last: f64,
    /// Page number when this is a table-of-contents line.
    toc: Option<String>,
    /// The characters with their style, x, baseline and size (runs and text are rebuilt from them).
    chars: Vec<(char, Style, f64, f64, f64)>,
}

impl Line {
    fn add(&mut self, s: &str, st: Style) {
        match self.runs.last_mut() {
            Some(r) if r.st == st => r.t.push_str(s),
            _ => self.runs.push(Run { t: s.to_string(), st }),
        }
        self.text.push_str(s);
    }

    /// Lowest and highest baseline among the line's characters (a formula's line holds its
    /// numerators and denominators too).
    fn low(&self) -> f64 {
        self.chars.iter().filter(|c| !c.0.is_whitespace()).map(|c| c.3).fold(self.y, f64::min)
    }
    fn high(&self) -> f64 {
        self.chars.iter().filter(|c| !c.0.is_whitespace()).map(|c| c.3).fold(self.y, f64::max)
    }

    /// Runs and text from `chars`, marking smaller characters off the baseline as sub/superscripts.
    fn rebuild(&mut self) {
        // Baseline from the biggest letters and digits (delimiters' boxes sit lower).
        let alnum = self.chars.iter().any(|c| c.0.is_alphanumeric());
        let base = self.chars.iter().filter(|c| if alnum { c.0.is_alphanumeric() } else { !c.0.is_whitespace() }).max_by(|a, b| a.4.total_cmp(&b.4)).map(|c| (c.3, c.4));
        // (a line starting with a footnote marker takes the size and baseline of its text)
        if let (true, Some((by, bs))) = (alnum, base) {
            self.size = self.size.max(bs);
            if (self.y - by).abs() < 0.5 * bs {
                self.y = by;
            }
        }
        self.runs.clear();
        self.text.clear();
        let chars = std::mem::take(&mut self.chars);
        for &(c, mut st, _, y, size) in &chars {
            if let Some((by, bs)) = base {
                if !c.is_whitespace() && size < bs * 0.88 && (y - by).abs() > 0.08 * bs {
                    st.sub = y < by;
                    st.sup = y > by;
                }
            }
            let mut b = [0u8; 4];
            self.add(c.encode_utf8(&mut b), st);
        }
        self.chars = chars;
    }
}

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut sp = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !sp {
                out.push(' ');
            }
            sp = true;
        } else {
            out.push(c);
            sp = false;
        }
    }
    out
}

fn is_metadata(t: &str) -> bool {
    // Invisible metadata some figures carry (LaTeXiT sources, base64 blobs).
    t.contains("latexit") || t.contains("sha1_base64") ||
        t.split(' ').any(|w| w.len() >= 60 && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '='))
}

fn to_lines(gs: &[Glyph]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut pending = false;
    for g in gs {
        let blank = g.c.is_whitespace() || g.c.is_control();
        let s = g.size;
        let new = match lines.last() {
            None => true,
            Some(cur) => {
                // New line when the baseline moves, or when text jumps far sideways on the same
                // baseline (a keyword printed in the page margin next to the line).
                let jump = !blank && cur.end.is_some_and(|e| (g.x - e).abs() > 2.5 * s.max(cur.size));
                jump || (!blank && (g.y - cur.y).abs() > 2f64.max(0.6 * cur.size.max(s)))
            }
        };
        if new {
            if blank {
                continue;
            }
            lines.push(Line { y: g.y, x0: g.x, x1: 0.0, size: 0.0, runs: vec![], text: String::new(), end: None, row: false, col: 0, last: s, toc: None, chars: vec![] });
            pending = false;
        }
        let cur = lines.last_mut().unwrap();
        if blank {
            pending = !cur.text.is_empty();
            continue;
        }
        if (s > cur.size && (g.y - cur.y).abs() < 1.0) || cur.size == 0.0 {
            cur.size = s;
        }
        // Word breaks: a visible gap. Poppler also reports a space where only the font size
        // changes (small caps: "W HAT"), so its spaces need a real gap too.
        if let Some(e) = cur.end {
            let gap = g.x - e;
            let em = s.max(cur.last);
            if !cur.text.ends_with(' ') && (gap > 0.25 * em || (pending && (gap > 0.12 * em || gap < -em))) {
                cur.add(" ", g.style);
                cur.chars.push((' ', g.style, e, g.y, s));
            }
        }
        pending = false;
        cur.last = s;
        cur.end = Some(g.x + g.w);
        cur.x1 = cur.x1.max(g.x + g.w);
        let mut b = [0u8; 4];
        // The line's baseline is its first letter's, not a delimiter's (big braces sit lower).
        if g.c.is_alphanumeric() && !cur.chars.iter().any(|c| c.0.is_alphanumeric()) {
            cur.y = g.y;
        }
        cur.add(g.c.encode_utf8(&mut b), g.style);
        cur.chars.push((g.c, g.style, g.x, g.y, s));
    }
    attach_scripts(&mut lines);
    for l in lines.iter_mut() {
        l.rebuild();
        l.text = collapse(&l.text).trim().to_string();
        for r in l.runs.iter_mut() {
            r.t = collapse(&r.t);
        }
        if let Some(r) = l.runs.first_mut() {
            r.t = r.t.trim_start().to_string();
        }
        if let Some(r) = l.runs.last_mut() {
            r.t = r.t.trim_end().to_string();
        }
        l.runs.retain(|r| !r.t.is_empty());
    }
    lines.retain(|l| !l.text.is_empty() && !is_metadata(&l.text));
    lines
}

/// Sub- and superscripts that Poppler reports apart from their line (y₁, x², w_{n−1}) go back
/// into it at their x position.
fn attach_scripts(lines: &mut Vec<Line>) {
    let mut i = 0;
    while i < lines.len() {
        let sm = &lines[i];
        let sm_size = sm.chars.iter().map(|c| c.4).fold(0.0, f64::max);
        let n = sm.chars.iter().filter(|c| !c.0.is_whitespace()).count();
        let target = if n == 0 || n > 16 {
            None
        } else {
            lines
                .iter()
                .enumerate()
                .filter(|&(j, l)| {
                    if j == i || (sm.y - l.y).abs() <= 0.5 {
                        return false;
                    }
                    let script = l.size >= sm_size / 0.86
                        && sm.y >= l.y - 0.45 * l.size && sm.y <= l.y + 0.6 * l.size
                        && sm.x0 >= l.x0 - 0.3 * l.size && sm.x0 <= l.x1 + 0.4 * l.size;
                    // A short piece filling the gap right after a line ("Y = {y₁ , y₂ …": big
                    // delimiters give the whole word a lower box).
                    let in_gap = n <= 6 && (sm.y - l.y).abs() <= 0.8 * l.size
                        && sm.x0 >= l.x1 - 1.0 && sm.x0 - l.x1 < 0.8 * l.size
                        && lines.iter().any(|o| (o.y - l.y).abs() < 1.0 && o.x0 >= sm.x1 - 1.0 && o.x0 - sm.x1 < 0.8 * l.size);
                    // A word with a big bracket in it ("{positive," "negative}").
                    let t = sm.text.trim().trim_end_matches(['.', ',', ';', ':']);
                    let bracketed = n <= 40 && (t.starts_with(['{', '[', '(', '⟨', '|']) || t.ends_with(['}', ']', ')', '⟩', '|']))
                        && (sm.y - l.y).abs() <= 0.85 * l.size
                        && ((sm.x0 - l.x1 > -1.0 && sm.x0 - l.x1 < 0.8 * l.size) || (l.x0 - sm.x1 > -1.0 && l.x0 - sm.x1 < 0.8 * l.size));
                    script || in_gap || bracketed
                })
                .min_by(|a, b| (a.1.y - sm.y).abs().total_cmp(&(b.1.y - sm.y).abs()))
                .map(|(j, _)| j)
        };
        let Some(j) = target else {
            i += 1;
            continue;
        };
        let sm = lines.remove(i);
        let j = if j > i { j - 1 } else { j };
        let l = &mut lines[j];
        for ch in sm.chars.into_iter().filter(|c| !c.0.is_whitespace()) {
            let at = l.chars.iter().position(|c| c.2 > ch.2).unwrap_or(l.chars.len());
            l.chars.insert(at, ch);
        }
        l.x1 = l.x1.max(sm.x1);
        l.x0 = l.x0.min(sm.x0);
        l.end = Some(l.end.unwrap_or(0.0).max(sm.x1));
        // (lines[i] is now the next unvisited line)
    }
}

/// Poppler's reading order jumps around inside figures and tables. Rebuild it: lines top to
/// bottom, pieces of one line (same baseline, word-sized gap) joined, and two-column pages read
/// column by column between full-width elements.
fn order(mut lines: Vec<Line>, w: f64) -> Vec<Line> {
    lines.sort_by(|a, b| b.y.total_cmp(&a.y));
    let body = body_size(&lines);
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let y0 = lines[i].y;
        let mut j = i;
        while j < lines.len() && y0 - lines[j].y < 1.5 {
            j += 1;
        }
        let mut cl: Vec<Line> = lines[i..j].to_vec();
        cl.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let start = out.len();
        let pieces = cl.len();
        for (pi, l) in cl.into_iter().enumerate() {
            if out.len() > start {
                let alone = out.len() == start + 1;
                let m = out.last_mut().unwrap();
                let gap = l.x0 - m.x1;
                let em = m.size.max(l.size);
                let mono = is_mono(m) && is_mono(&l);
                // Heading numbers sit an em or more before the title ("1.6   How Language Models…").
                let heading = (m.size - l.size).abs() < 0.5 && m.size >= body * 1.15;
                // A lone section number ("1", "2.3", "A") before its title, as in contents lists.
                let number = alone && m.text.len() <= 6 && m.text.trim_end_matches('.').split('.').all(|p| !p.is_empty() && (p.chars().all(|c| c.is_ascii_digit()) || (p.len() == 1 && p.chars().all(|c| c.is_ascii_uppercase()))));
                if gap > -0.3 * em && (gap < 1.0 * em || ((heading || number) && gap < 3.0 * em) || (mono && gap < 20.0 * em)) {
                    // Code keeps its alignment: one space per character width of the gap.
                    let spaces = if mono { ((gap / (0.6 * em)).round() as usize).max(1) } else { 1 };
                    let st = l.runs.first().map_or(Style::default(), |r| r.st);
                    m.add(&" ".repeat(spaces), st);
                    for r in &l.runs {
                        m.add(&r.t, r.st);
                    }
                    m.chars.extend(l.chars.iter().copied());
                    if !mono {
                        m.text = collapse(&m.text);
                    }
                    m.x1 = m.x1.max(l.x1);
                    m.size = m.size.max(l.size);
                    continue;
                }
                // A lone page number at the far right of a line: a table-of-contents entry.
                if alone && pi + 1 == pieces && is_page_number(&l.text) && m.text.chars().any(char::is_alphabetic) && m.toc.is_none() {
                    strip_leaders(m);
                    m.toc = Some(l.text.clone());
                    m.x1 = l.x1;
                    continue;
                }
            }
            out.push(l);
        }
        // Dot leaders with the number in the same piece: "1.1 What is … . . . . 3".
        for m in out[start..].iter_mut() {
            if m.toc.is_none() {
                if let Some((title_len, num)) = leader_split(&m.text) {
                    let _ = title_len;
                    m.toc = Some(num);
                    strip_number(m);
                    strip_leaders(m);
                }
            }
        }
        i = j;
    }

    // Two columns: enough long body-text lines left of the middle and right of it, and few
    // that span it (figure labels alone must not make a page look two-column).
    let mid = w / 2.0;
    // (any text-like size: an abstract set smaller than the body is still a column)
    let long = |l: &&Line| l.text.len() > 30 && l.size > body * 0.8 && l.size < body * 1.4;
    let left = out.iter().filter(long).filter(|l| l.x1 < mid + 10.0).count();
    let right = out.iter().filter(long).filter(|l| l.x0 > mid - 10.0).count();
    let span = out.iter().filter(long).filter(|l| l.x0 < mid - 20.0 && l.x1 > mid + 20.0).count();
    if left < 5 || right < 5 || span * 3 > left + right {
        return out;
    }
    let mut res = Vec::with_capacity(out.len());
    let (mut lcol, mut rcol): (Vec<Line>, Vec<Line>) = (vec![], vec![]);
    for l in out {
        let mut l = l;
        if l.x0 < mid - 20.0 && l.x1 > mid + 20.0 {
            res.append(&mut lcol);
            res.append(&mut rcol);
            res.push(l);
        } else if l.x0 < mid {
            l.col = 1;
            lcol.push(l);
        } else {
            l.col = 2;
            rcol.push(l);
        }
    }
    res.append(&mut lcol);
    res.append(&mut rcol);
    res
}

fn is_mono(l: &Line) -> bool {
    // (List bullets and dashes often come from a different font.)
    let punct = |t: &str| t.trim().chars().all(|c| c.is_whitespace() || "•◦‣∙·–—-*".contains(c));
    !l.runs.is_empty() && l.runs.iter().all(|r| r.st.mono || punct(&r.t)) && l.text.chars().any(char::is_alphanumeric)
}

fn is_page_number(t: &str) -> bool {
    let t = t.trim();
    !t.is_empty() && t.len() <= 5 && (t.chars().all(|c| c.is_ascii_digit()) || t.chars().all(|c| "ivxlcdm".contains(c)))
}

/// "Title . . . . . 12" → (length of the title part, "12").
fn leader_split(t: &str) -> Option<(usize, String)> {
    let t = t.trim_end();
    let (head, num) = t.rsplit_once(' ')?;
    if !is_page_number(num) {
        return None;
    }
    let dots = head.chars().rev().take_while(|c| *c == '.' || *c == ' ' || *c == '·' || *c == '…').filter(|c| *c != ' ').count();
    (dots >= 3).then(|| (head.len(), num.to_string()))
}

/// Remove the trailing page number from a line's runs.
fn strip_number(l: &mut Line) {
    while let Some(r) = l.runs.last_mut() {
        let t = r.t.trim_end();
        match t.rsplit_once(' ') {
            Some((head, num)) if is_page_number(num) => {
                r.t = head.to_string();
                break;
            }
            None if is_page_number(t) => {
                l.runs.pop();
            }
            _ => break,
        }
    }
}

/// Remove dot leaders (". . . .") from the end of a line.
fn strip_leaders(l: &mut Line) {
    while let Some(r) = l.runs.last_mut() {
        let t = r.t.trim_end_matches(|c: char| c == '.' || c == ' ' || c == '·' || c == '…').to_string();
        if t.is_empty() {
            l.runs.pop();
            continue;
        }
        r.t = t;
        break;
    }
    l.text = collapse(&l.runs.iter().map(|r| r.t.as_str()).collect::<String>()).trim().to_string();
}

/// "(1.2) It was…" / "(12a) …": a numbered example.
fn is_example(t: &str) -> bool {
    let Some(rest) = t.strip_prefix('(') else { return false };
    let Some(i) = rest.find(')') else { return false };
    let label = &rest[..i];
    let after = &rest[i + 1..];
    !label.is_empty() && label.len() <= 6 && label.starts_with(|c: char| c.is_ascii_digit()) &&
        label.chars().all(|c| c.is_ascii_digit() || c == '.' || c.is_ascii_lowercase()) &&
        after.starts_with(' ') && after.trim().chars().count() > 3 &&
        // "(2022) showed…" is a citation year.
        !(label.len() == 4 && label.chars().all(|c| c.is_ascii_digit()) && (label.starts_with("19") || label.starts_with("20")))
}

// ---- 2. lines → blocks ------------------------------------------------------------------
fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

/// The body text size: the most common size of long lines (a page full of small table text
/// must not make the running text look like headings).
fn body_size(lines: &[Line]) -> f64 {
    let long = mode(lines.iter().filter(|l| l.text.len() > 40 && l.size >= 8.0).map(|l| (l.size, l.text.len() as f64)));
    long.or_else(|| mode(lines.iter().map(|l| (l.size, l.text.len() as f64)))).unwrap_or(10.0)
}

/// Most common value (rounded to 0.5), weighted, e.g. font size weighted by amount of text.
fn mode(pairs: impl Iterator<Item = (f64, f64)>) -> Option<f64> {
    let mut m: Vec<(i64, f64)> = Vec::new();
    for (v, w) in pairs {
        let k = (v * 2.0).round() as i64;
        match m.iter_mut().find(|(kk, _)| *kk == k) {
            Some(e) => e.1 += w,
            None => m.push((k, w)),
        }
    }
    m.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| *k as f64 / 2.0)
}

fn is_caption(t: &str) -> bool {
    for p in ["Figure", "Fig.", "Table", "Algorithm", "Listing"] {
        if let Some(rest) = t.strip_prefix(p) {
            return rest.trim_start().starts_with(|c: char| c.is_ascii_digit());
        }
    }
    false
}

/// "Figure 3:" / "Table 2." — a caption label rather than a sentence mentioning a figure.
fn caption_punct(t: &str) -> bool {
    let rest = t.trim_start_matches(|c: char| c.is_alphabetic() || c == '.').trim_start();
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let rest = if t.split(' ').nth(1).is_some_and(|n| n.ends_with('.')) { ". " } else { rest };
    rest.starts_with(':') || rest.starts_with(". ") || rest.starts_with('|')
}

/// "(3.12)" or "(4a)" at the end of a line: an equation number.
fn has_eqnum(t: &str) -> bool {
    let Some(inner) = t.strip_suffix(')') else { return false };
    let Some(i) = inner.rfind('(') else { return false };
    let s = &inner[i + 1..];
    let s = s.strip_suffix(|c: char| c.is_ascii_lowercase()).unwrap_or(s);
    // (a sentence ending in a list marker, "… of the time (3)", is text)
    let words = inner[..i].split_whitespace().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3).count();
    words < 4 && !s.is_empty() && s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn ends_with_any(t: &str, set: &str) -> bool {
    t.chars().last().is_some_and(|c| set.contains(c))
}

fn join(block: &mut Block, l: &Line) {
    let next_lower = l.text.starts_with(|c: char| c.is_lowercase());
    if let Some(last) = block.runs.last_mut() {
        if soft_hyphen(&last.t) && next_lower {
            last.t.pop();
        } else if !last.t.ends_with(' ') && !last.t.ends_with('-') {
            last.t.push(' ');
        }
    }
    for r in &l.runs {
        match block.runs.last_mut() {
            Some(last) if last.st == r.st => last.t.push_str(&r.t),
            _ => block.runs.push(r.clone()),
        }
    }
    block.bot = l.y;
}

/// Blocks, and the characters that went into text (not figures), as (x × 10, y × 10, char).
fn to_blocks(mut lines: Vec<Line>, w: f64, h: f64) -> (Vec<Block>, std::collections::HashSet<(i64, i64, char)>) {
    let mut in_text = std::collections::HashSet::new();
    if lines.is_empty() {
        return (vec![], in_text);
    }
    let body = body_size(&lines);
    let body_lines: Vec<&Line> = lines.iter().filter(|l| (l.size - body).abs() < 0.6).collect();
    // Text margins per column (index = Line::col).
    let mid = w / 2.0;
    let mut margins = [0.0f64; 3];
    let mut rights = [1e9f64; 3];
    for c in 0..3u8 {
        let bl: Vec<&&Line> = body_lines.iter().filter(|l| c == 0 || l.col == c).collect();
        margins[c as usize] = mode(bl.iter().map(|l| (l.x0, l.text.len() as f64))).unwrap_or(0.0);
        let long_len = if c == 0 { 50 } else { 25 };
        let r = median(bl.iter().filter(|l| l.text.len() > long_len).map(|l| l.x1).collect());
        rights[c as usize] = if r == 0.0 { 1e9 } else { r };
    }
    let has_cols = lines.iter().any(|l| l.col != 0);
    if has_cols {
        let bl: Vec<&&Line> = body_lines.iter().filter(|l| l.col == 1).collect();
        margins[0] = mode(bl.iter().map(|l| (l.x0, l.text.len() as f64))).unwrap_or(0.0);
        let r = median(body_lines.iter().filter(|l| l.col == 2 && l.text.len() > 25).map(|l| l.x1).collect());
        rights[0] = if r == 0.0 { 1e9 } else { r };
    }
    let col_x = |c: u8| match c { 1 => (0.0, mid), 2 => (mid, w), _ => (0.0, w) };
    let gaps: Vec<f64> = body_lines.windows(2).map(|w| w[0].y - w[1].y).filter(|g| *g > 0.0 && *g < body * 3.0).collect();
    let lead = match median(gaps) {
        0.0 => body * 1.2,
        g => g,
    };

    // Running header (first line, near the top) and page number / footer (last line, near the
    // bottom). Figures never reach above the header line (or the top margin if there is none).
    // Everything on or above the header's baseline goes (stray glyphs included); likewise
    // on or below the footer's.
    let mut top_limit = h * 0.94;
    // (a page number stands alone: "Petroni3" in an author list isn't one)
    let digit = |l: &Line| l.text.split_whitespace().any(|t| t.len() <= 4 && t.chars().all(|c| c.is_ascii_digit()) && !(t.len() == 4 && (t.starts_with("19") || t.starts_with("20"))));
    // (a running header is the topmost line of the page: a number in a table cell isn't one)
    let top_y = lines.iter().map(|l| l.y).fold(f64::MIN, f64::max);
    let header = lines.iter().filter(|l| l.y > h * 0.85 && l.y > top_y - 3.0 && l.text.len() < 120 && l.size <= body * 1.1 && digit(l)).map(|l| l.y).fold(None, |a: Option<f64>, y| Some(a.map_or(y, |a| a.min(y))));
    if let Some(hy) = header {
        top_limit = hy - 7.0;
        lines.retain(|l| l.y < hy - 2.0);
    }
    let footer = lines.iter().filter(|l| l.y < h * 0.1 && l.text.len() < 60 && l.size <= body * 1.1 && digit(l)).map(|l| l.y).fold(None, |a: Option<f64>, y| Some(a.map_or(y, |a| a.max(y))));
    if let Some(fy) = footer {
        lines.retain(|l| l.y > fy + 1.0);
    }
    if lines.is_empty() {
        return (vec![], in_text);
    }
    // Contents lines are nested by their indent: the distinct left edges on the page, in order.
    let mut toc_xs: Vec<f64> = Vec::new();
    {
        let mut xs: Vec<f64> = lines.iter().filter(|l| l.toc.is_some()).map(|l| l.x0).collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        for x in xs {
            if toc_xs.last().is_none_or(|&l| x - l > 4.0) {
                toc_xs.push(x);
            }
        }
    }

    let is_margin_note = |l: &Line| {
        let (m, r) = (margins[l.col as usize], rights[l.col as usize]);
        l.toc.is_none() && (l.x0 < m - 20.0 || l.x0 > r - 2.0) && l.text.len() < 45 && l.size <= body + 0.5 && !is_mono(l)
    };
    // Table rows: several separate pieces of text on one baseline within a column (margin keywords aside).
    let kept: Vec<(f64, u8)> = lines.iter().filter(|l| !is_margin_note(l)).map(|l| (l.y, l.col)).collect();
    for l in lines.iter_mut() {
        l.row = kept.iter().filter(|(y, c)| (*y - l.y).abs() < 1.5 && *c == l.col).count() > 1;
    }

    let mut blocks: Vec<Block> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut prev: Option<Line> = None;
    for (k, l) in lines.iter().enumerate() {
        // Margin keywords and bare page numbers near the bottom are not part of the text.
        if is_margin_note(l) || (l.y < h * 0.09 && l.text.len() <= 4 && l.text.chars().all(|c| c.is_ascii_digit() || "ivxlc".contains(c))) {
            continue;
        }
        let (margin, right) = (margins[l.col as usize], rights[l.col as usize]);
        if std::env::var_os("MOCHA_LINES").is_some() {
            eprintln!("c{} row={} y={:6.1} x0={:5.1} x1={:5.1} s={:4.1} {}", l.col, l.row as u8, l.y, l.x0, l.x1, l.size, l.text.chars().take(70).collect::<String>());
        }
        let words = l.text.split(' ').count();
        // Headings: larger text, or a short line set entirely in bold (paper section titles).
        let all_bold = l.runs.iter().all(|r| r.st.bold && !r.st.mono) && l.text.len() < 90 && l.text.chars().any(char::is_alphabetic) &&
            !ends_with_any(&l.text, ".,;:") && l.size >= body * 0.95;
        let big = (l.size >= body * 1.15 && l.text.len() < 160) || all_bold;
        let small = l.size < body * 0.88;
        let cap = is_caption(&l.text) && (l.size < body - 0.3 || l.runs.first().is_some_and(|r| r.st.bold) || caption_punct(&l.text));
        // A body-size line right under the previous text line, starting near the margin, is text
        // (e.g. the short last line of a list item), not a figure label.
        let continues_text = (l.size - body).abs() < 0.6 && l.x0 < margin + 40.0 &&
            prev.as_ref().is_some_and(|p| p.y - l.y > 0.0 && p.y - l.y <= lead * 1.3 && (p.size - body).abs() < 0.6) &&
            !matches!(&cur, Some(b) if b.kind == Kind::Fig);
        let in_cap = matches!(&cur, Some(b) if b.kind == Kind::Cap) && prev.as_ref().is_some_and(|p| p.y - l.y <= lead * 1.45);
        let code_cont = matches!(&cur, Some(b) if b.kind == Kind::Code && b.raw.last().is_some_and(|r| (r.1 - l.size).abs() < 0.3))
            && prev.as_ref().is_some_and(|p| p.y - l.y > 0.0 && p.y - l.y <= l.size * 1.6);
        let code = is_mono(l) && l.size <= body + 0.5 && (l.size >= body * 0.84 || (l.text.split_whitespace().count() >= 7 && l.text.split_whitespace().filter(|w| w.chars().count() > 1).count() * 2 > l.text.split_whitespace().count()) || code_cont) && !big && !cap;
        let example = is_example(&l.text) && !cap;
        let ex_cont = matches!(&cur, Some(b) if b.kind == Kind::Ex && l.x0 > b.x0 + 4.0) && prev.as_ref().is_some_and(|p| p.y - l.y > 0.0 && p.y - l.y <= lead * 1.3);
        // A line of display math: an equation with hardly any words ("P(+|x) = σ(w·x + b)").
        let mathy = (l.text.contains('=') || l.text.starts_with(['=', '≤', '≥', '<', '>', '≈'])) && l.text.chars().count() < 120 && {
            let fns = ["exp", "log", "max", "min", "argmax", "argmin", "softmax", "sigmoid", "logit", "where", "and", "for", "if", "otherwise", "count", "sim", "cos", "sin", "tanh", "relu"];
            l.text
                .split(|c: char| !c.is_alphabetic())
                .filter(|w| w.chars().count() >= 3 && !fns.contains(&w.to_lowercase().as_str()))
                .count() <= 1
        };
        // A footnote at the foot of the page: small text with real words (or its lone marker).
        let foot = small && !l.row && l.y < h * 0.15 && l.size >= body * 0.72
            && (l.text.split(' ').filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 4).count() >= 1 || (l.text.chars().count() <= 3 && !l.text.chars().any(|c| c.is_alphanumeric())));
        // Title, authors and affiliations: under a title, before any running text.
        let front = l.y > h * 0.7 && l.size >= body * 0.95 && !l.text.contains('=') && blocks.iter().any(|b| matches!(b.kind, Kind::H(_)))
            && !blocks.iter().any(|b| b.kind == Kind::P && b.lines >= 3) && !matches!(&cur, Some(b) if b.kind == Kind::P && b.lines >= 3);
        let debris = !big && !cap && !in_cap && !code && !example && !ex_cont && !foot && !front &&
            (mathy || (l.row && !(words >= 6 && (l.size - body).abs() < 0.6 && l.x1 - l.x0 > 0.7 * (right.min(w) - margin))) || (words <= 5 && !ends_with_any(l.text.trim_end_matches(|c: char| c.is_ascii_digit() && l.text.len() > 3), ".!?:;,)]\"”'") && l.x1 - l.x0 < 0.6 * (right.min(w) - margin) && !continues_text) || l.text.chars().count() <= 3 || has_eqnum(&l.text) ||
                (small && l.x0 > margin + 25.0 && l.y > h * 0.25) || l.size < body * 0.72);
        if !debris {
            in_text.extend(l.chars.iter().map(|c| ((c.2 * 10.0).round() as i64, (c.3 * 10.0).round() as i64, c.0)));
        }

        if let Some(num) = &l.toc {
            blocks.extend(cur.take());
            let depth = (toc_xs.iter().take_while(|&&x| x <= l.x0 + 4.0).count().max(1) - 1).min(3) as u8;
            let mut b = Block::new(Kind::Toc(depth), l);
            b.aside = num.clone();
            if l.runs.iter().all(|r| r.st.bold) {
                b.indent = true; // chapter-level entry
            }
            blocks.push(b);
        } else if code {
            let near = prev.as_ref().is_some_and(|p| p.y - l.y > 0.0 && p.y - l.y <= lead * 1.8);
            match &mut cur {
                Some(b) if b.kind == Kind::Code && near => {
                    b.raw.push((l.x0, l.size, l.runs.clone()));
                    b.bot = l.y;
                }
                _ => {
                    blocks.extend(cur.take());
                    let mut b = Block::new(Kind::Code, l);
                    b.raw.push((l.x0, l.size, l.runs.clone()));
                    cur = Some(b);
                }
            }
        } else if example {
            blocks.extend(cur.take());
            cur = Some(Block::new(Kind::Ex, l));
        } else if ex_cont {
            if let Some(b) = &mut cur {
                join(b, l);
            }
        } else if big {
            let lvl = if l.size >= body * 1.7 { 1 } else if l.size >= body * 1.3 { 2 } else if l.size >= body * 1.1 { 3 } else { 3 };
            match &mut cur {
                Some(b) if b.kind == Kind::H(lvl) && prev.as_ref().is_some_and(|p| p.y - l.y < l.size * 1.6) => join(b, l),
                _ => {
                    blocks.extend(cur.take());
                    cur = Some(Block::new(Kind::H(lvl), l));
                }
            }
        } else if debris {
            match &mut cur {
                Some(b) if b.kind == Kind::Fig && b.col == l.col => {
                    b.bot = b.bot.min(l.low() - l.size * 0.35);
                    b.top = b.top.max(l.high() + l.size);
                }
                _ => {
                    blocks.extend(cur.take());
                    let mut f = Block::fig(l.high() + l.size, l.low() - l.size * 0.35, col_x(l.col));
                    f.col = l.col;
                    cur = Some(f);
                }
            }
        } else if cap {
            blocks.extend(cur.take());
            // Graphics have no text, so a captioned figure spans everything between the previous
            // text block (or the header) and its caption.
            // (what is "above" is in the same column, or spans the page)
            let same = |b: &Block| l.col == 0 || b.col == l.col || b.col == 0;
            // A figure that is a box of small text (a worked example) with its caption below:
            // the small paragraphs just above the caption are part of the figure.
            let mut k = blocks.len();
            while k > 0 && same(&blocks[k - 1]) && (blocks[k - 1].kind == Kind::Fig || (blocks[k - 1].kind == Kind::P && blocks[k - 1].size < body * 0.95 && blocks[k - 1].lines <= 14)) {
                k -= 1;
            }
            // (only with pieces of graphics among them: a plain run of small paragraphs is text)
            let boxed = blocks[k..].iter().any(|b| b.kind == Kind::P) && blocks[k..].iter().any(|b| b.kind == Kind::Fig);
            if boxed {
                let top = blocks[k..].iter().map(|b| b.top).fold(f64::MIN, f64::max) + 3.0;
                blocks.truncate(k);
                let mut f = Block::fig(top, l.y + l.size, col_x(l.col));
                f.col = l.col;
                blocks.push(f);
            }
            let last = blocks.iter().rposition(|b| same(b));
            if let Some(k) = last.filter(|&k| blocks[k].kind == Kind::Fig) {
                // Below the descenders of the text above.
                let lim = blocks[..k].iter().rev().find(|b| same(b)).map_or(top_limit, |b| b.bot - 4.0);
                let above = &mut blocks[k];
                if !boxed {
                    above.top = above.top.max(lim);
                }
                above.bot = above.bot.min(l.y + l.size);
                if l.col == 0 {
                    (above.x0, above.x1) = (0.0, w);
                }
            } else {
                let from = last.map_or(top_limit, |k| blocks[k].bot);
                if from - (l.y + l.size) > lead * 2.5 {
                    let top = last.map_or(top_limit, |k| blocks[k].bot - 4.0);
                    let mut f = Block::fig(top, l.y + l.size, col_x(l.col));
                    f.col = l.col;
                    blocks.push(f);
                }
            }
            cur = Some(Block::new(Kind::Cap, l));
        } else if small && l.y < h * 0.3 {
            match &mut cur {
                Some(b) if b.kind == Kind::Fn && !l.text.starts_with(|c: char| c.is_ascii_digit()) => join(b, l),
                _ => {
                    blocks.extend(cur.take());
                    cur = Some(Block::new(Kind::Fn, l));
                }
            }
        } else {
            let gap = prev.as_ref().map_or(0.0, |p| p.y - l.y);
            // Paragraphs start with a first-line indent (only after a line that ended a paragraph);
            // list items start when x moves back left after a multi-line item.
            let dx = prev.as_ref().map_or(0.0, |p| l.x0 - p.x0);
            let prev_ended = prev.as_ref().is_some_and(|p| p.x1 < right - 15.0 || ends_with_any(&p.text, ".!?:\"”"));
            let indented = if prev.is_some() { dx > 6.0 && dx < 30.0 && prev_ended } else { l.x0 > margin + 6.0 && l.x0 < margin + 30.0 };
            // A reference entry with a hanging indent: its first line is short, the rest are set in.
            let hang = indented && prev.is_some() && matches!(&cur, Some(b) if b.kind == Kind::P && b.lines == 1 && !b.indent)
                && lines.get(k + 1).is_some_and(|n| n.col == l.col && (n.x0 - l.x0).abs() < 2.0 && prev.as_ref().is_some_and(|p| p.y - l.y <= lead * 1.3));
            let indented = indented && !hang;
            let outdent = prev.is_some() && dx < -6.0 && cur.as_ref().is_some_and(|b| b.lines > 1);
            let in_text = matches!(&cur, Some(b) if b.kind == Kind::P || b.kind == Kind::Cap);
            let short_end = !hang && prev.as_ref().is_some_and(|p| p.x1 < right - 40.0 && ends_with_any(&p.text, ".!?:\"”"));
            let start_new = !in_text || gap > lead * 1.45 || indented || outdent || short_end;
            let cap_cont = matches!(&cur, Some(b) if b.kind == Kind::Cap) && gap <= lead * 1.45 && !indented;
            if start_new && !cap_cont {
                blocks.extend(cur.take());
                let mut b = Block::new(Kind::P, l);
                b.indent = indented;
                cur = Some(b);
            } else if let Some(b) = &mut cur {
                // A second line at the same indent as the first: the whole paragraph is set in.
                if b.kind == Kind::P && b.indent && b.lines == 1 && (l.x0 - b.x0).abs() < 2.0 {
                    b.quote = true;
                }
                join(b, l);
                b.lines += 1;
            }
        }
        prev = Some(l.clone());
    }
    blocks.extend(cur.take());
    if std::env::var_os("MOCHA_BLOCKS").is_some() {
        for b in &blocks {
            eprintln!("block {:?} col{} top {:.0} bot {:.0} x {:.0}-{:.0} {}", b.kind, b.col, b.top, b.bot, b.x0, b.x1, b.text().chars().take(40).collect::<String>());
        }
    }
    merge_figures(&mut blocks, lead, has_cols);
    // Footnotes at the foot of a column come after the page's text, not in the middle of it.
    if has_cols {
        let (foot, rest): (Vec<Block>, Vec<Block>) = blocks.drain(..).partition(|b| b.kind == Kind::Fn);
        blocks = rest;
        blocks.extend(foot);
    }
    blocks.retain(|b| b.kind != Kind::Fig || b.top - b.bot > 6.0);
    for b in blocks.iter_mut().filter(|b| b.kind == Kind::Code) {
        code_runs(b);
    }
    (blocks, in_text)
}

/// One figure is often detected as several pieces (its labels split it up). Merge pieces that
/// touch or overlap, together with short text caught between them.
fn merge_figures(blocks: &mut Vec<Block>, lead: f64, cols: bool) {
    let overlaps_x = |a: &Block, b: &Block| b.x0 < a.x1 && b.x1 > a.x0;
    let mut i = 0;
    while i < blocks.len() {
        if blocks[i].kind != Kind::Fig {
            i += 1;
            continue;
        }
        // A one-line monospaced label just above the figure (a diagram's token row) belongs to it.
        while i > 0 {
            let (p, f) = (&blocks[i - 1], &blocks[i]);
            if !(p.kind == Kind::Code && p.raw.len() <= 1 && overlaps_x(f, p) && p.bot - f.top < lead * 1.6 && p.bot >= f.top - 2.0) {
                break;
            }
            let p = blocks.remove(i - 1);
            i -= 1;
            blocks[i].top = blocks[i].top.max(p.top + 2.0);
        }
        loop {
            let Some(next) = blocks.get(i + 1) else { break };
            let f = &blocks[i];
            let absorb = if next.kind == Kind::Fig {
                // Pieces that overlap vertically are one figure whatever their columns.
                (overlaps_x(f, next) && f.bot - next.top < lead * 2.0) || (next.top > f.bot + 1.0 && (!cols || overlaps_x(f, next)))
            } else if next.kind == Kind::Code && next.raw.len() <= 1 && overlaps_x(f, next) && f.bot - next.top < lead * 1.6 {
                // A one-line monospaced label right under a diagram.
                true
            } else if matches!(next.kind, Kind::P | Kind::H(_)) && next.lines <= 2 && next.text().len() < 90 {
                // Text inside the figure's span, or a label between two pieces.
                let inside = next.top <= f.top + 2.0 && next.bot >= f.bot - 2.0;
                let between = blocks.get(i + 2).is_some_and(|after| after.kind == Kind::Fig && overlaps_x(f, after) && f.bot - after.top < lead * 4.0);
                inside || between
            } else {
                false
            };
            if !absorb {
                break;
            }
            let n = blocks.remove(i + 1);
            let f = &mut blocks[i];
            f.top = f.top.max(n.top);
            f.bot = f.bot.min(n.bot - if n.kind == Kind::Fig { 0.0 } else { 3.0 });
            if n.kind == Kind::Fig {
                f.x0 = f.x0.min(n.x0);
                f.x1 = f.x1.max(n.x1);
            }
        }
        i += 1;
    }
}

/// Code lines keep their breaks and indentation (relative to the leftmost line).
fn code_runs(b: &mut Block) {
    let left = b.raw.iter().map(|(x, _, _)| *x).fold(f64::INFINITY, f64::min);
    let mut runs: Vec<Run> = Vec::new();
    for (k, (x, size, line)) in b.raw.iter().enumerate() {
        let indent = (((x - left) / (0.6 * size)).round().max(0.0)) as usize;
        let mut first = true;
        for r in line {
            let mut t = r.t.clone();
            if first {
                t = format!("{}{}{}", if k > 0 { "\n" } else { "" }, " ".repeat(indent), t);
                first = false;
            }
            match runs.last_mut() {
                Some(last) if last.st == r.st => last.t.push_str(&t),
                _ => runs.push(Run { t, st: r.st }),
            }
        }
    }
    b.runs = runs;
}

pub fn page(p: &poppler::Page) -> Page {
    let (w, h) = p.size();
    let glyphs = crate::pdf::glyphs(p);
    let lines = order(to_lines(&glyphs), w);
    let body = body_size(&lines);
    let (mut blocks, in_text) = to_blocks(lines, w, h);
    for b in blocks.iter_mut().filter(|b| b.kind == Kind::Fig) {
        b.glyphs = glyphs
            .iter()
            .filter(|g| !g.c.is_whitespace() && g.x >= b.x0 - 3.0 && g.x + g.w <= b.x1 + 4.0 && g.y >= b.bot - 1.0 && g.y <= b.top + 1.0)
            .map(|g| MathGlyph { c: g.c, x: g.x, y: g.y, w: g.w, size: g.size, italic: g.style.italic, bold: g.style.bold, ext: g.style.ext, top: g.top, bot: g.bot, text: in_text.contains(&((g.x * 10.0).round() as i64, (g.y * 10.0).round() as i64, g.c)) })
            .collect();
    }
    Page { blocks, width: w, body }
}

/// The headings of a page (level 1–3 as in `Kind::H`, and the text).
pub fn page_headings(p: &Page) -> Vec<(u8, String)> {
    p.blocks
        .iter()
        .filter_map(|b| match b.kind {
            Kind::H(l) => Some((l, b.text().split_whitespace().collect::<Vec<_>>().join(" "))),
            _ => None,
        })
        // (a heading starts with a capital or a number; "ing data. 6.2 Human…" is a stray run-in)
        .filter(|(_, t)| !t.is_empty() && t.chars().count() <= 110 && !t.starts_with(|c: char| c.is_lowercase()))
        .collect()
}

/// A table of contents from the headings of a document without an outline: the numbering
/// gives the depth ("2" → 0, "2.1" → 1); unnumbered headings are top level when they are
/// "Abstract", "References" and the like, otherwise they hang under the previous heading.
pub fn headings_outline(per_page: &[(i32, Vec<(u8, String)>)]) -> Vec<crate::pdf::OutlineItem> {
    let number = |t: &str| -> Option<usize> {
        let first = t.split_whitespace().next()?.trim_end_matches('.');
        let parts: Vec<&str> = first.split('.').collect();
        let ok = parts.iter().all(|p| !p.is_empty() && (p.chars().all(|c| c.is_ascii_digit()) || (p.len() == 1 && p.chars().all(|c| c.is_ascii_uppercase()))));
        (ok && t.split_whitespace().nth(1).is_some()).then(|| parts.len() - 1)
    };
    let top = |t: &str| {
        let l = t.to_lowercase();
        ["abstract", "references", "bibliography", "acknowledg", "appendix", "conclusion", "introduction", "limitations", "ethic"].iter().any(|k| l.starts_with(k))
    };
    // Title and authors come before the abstract (or the first numbered section) on page 1.
    let mut all: Vec<(i32, &str)> = per_page.iter().flat_map(|(pg, hs)| hs.iter().map(move |(_, t)| (*pg, t.as_str()))).collect();
    if let Some(first) = all.iter().position(|(pg, t)| *pg == 1 && (t.to_lowercase().starts_with("abstract") || number(t) == Some(0))) {
        all.drain(..first);
    }
    let mut out: Vec<crate::pdf::OutlineItem> = Vec::new();
    let mut prev = 0usize;
    for (page, t) in all {
        if out.last().is_some_and(|o| o.title == t && o.page == page) {
            continue;
        }
        let depth = match number(t) {
            Some(d) => d,
            None if top(t) => 0,
            None => (prev + 1).min(3),
        }
        .min(3);
        prev = depth;
        out.push(crate::pdf::OutlineItem { level: depth as u32, title: t.to_string(), page });
    }
    out
}

/// A paragraph cut by the page break continues on the next page: true when `next`'s first
/// block continues `prev`'s last one.
pub fn continues(prev: &Page, next: &Page) -> bool {
    let (Some(a), Some(b)) = (prev.blocks.last(), next.blocks.first()) else { return false };
    a.kind == Kind::P && b.kind == Kind::P && !b.indent && !ends_with_any(a.text().trim_end(), ".!?:\"”)")
}

/// Text to append to a paragraph when joining across a page break ("" + hyphen removal flag).
pub fn joins_hyphen(prev_text: &str, next_text: &str) -> bool {
    soft_hyphen(prev_text.trim_end()) && next_text.starts_with(|c: char| c.is_lowercase())
}

/// A line-break hyphen ("repre-"), not part of a hyphenated word ("left-to-").
fn soft_hyphen(t: &str) -> bool {
    let Some(stem) = t.strip_suffix('-') else { return false };
    let word = stem.rsplit(' ').next().unwrap_or(stem);
    word.chars().last().is_some_and(|c| c.is_alphabetic()) && !word.contains('-')
}

/// Splits text into (segment, is_url) pieces.
pub fn split_urls(t: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut rest = t;
    while let Some(i) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
        let tail = &rest[i..];
        let mut end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        while end > 0 && tail[..end].ends_with(['.', ',', ';', ':', ')']) {
            end -= 1;
        }
        if i > 0 {
            out.push((&rest[..i], false));
        }
        out.push((&tail[..end], true));
        rest = &tail[end..];
    }
    if !rest.is_empty() {
        out.push((rest, false));
    }
    out
}

/// Pango markup for a block's runs (used by the Nautilus preview).
pub fn markup(runs: &[Run]) -> String {
    let mut s = String::new();
    for r in runs {
        for (seg, url) in split_urls(&r.t) {
            let mut m = gtk::glib::markup_escape_text(seg).to_string();
            if r.st.mono {
                m = format!("<span font_family=\"JetBrains Mono, monospace\" size=\"88%\">{m}</span>");
            }
            if r.st.bold {
                m = format!("<b>{m}</b>");
            }
            if r.st.italic {
                m = format!("<i>{m}</i>");
            }
            if r.st.sub {
                m = format!("<sub>{m}</sub>");
            } else if r.st.sup {
                m = format!("<sup>{m}</sup>");
            }
            if url {
                m = format!("<span foreground=\"#89b4fa\" underline=\"single\">{m}</span>");
            }
            s.push_str(&m);
        }
    }
    s
}

/// Joins a paragraph that `next` continues onto the end of `prev` (across a page break).
pub fn merge(prev: &mut Page, next: &mut Page) {
    if !continues(prev, next) {
        return;
    }
    let b = next.blocks.remove(0);
    let a = prev.blocks.last_mut().unwrap();
    let hy = joins_hyphen(&a.text(), &b.text());
    if let Some(last) = a.runs.last_mut() {
        let t = last.t.trim_end().to_string();
        last.t = if hy { t[..t.len() - 1].to_string() } else if t.ends_with('-') { t } else { t + " " };
    }
    for r in b.runs {
        match a.runs.last_mut() {
            Some(last) if last.st == r.st => last.t.push_str(&r.t),
            _ => a.runs.push(r),
        }
    }
}
