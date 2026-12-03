//! The reader window: a reflowed, Catppuccin Mocha text view of a PDF.

use crate::layout::{self, Block, Kind};
use crate::pdf::{self, FigImage, Formula, OutlineItem};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub const APP_ID: &str = "com.danielmeiborg.MochaReader";
/// Window width from which the sidebar is shown by default (half of a 1920px screen is below it).
const WIDE: i32 = 1300;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const FONTS: [(&str, &str); 5] = [
    ("Atkinson Hyperlegible", "\"Atkinson Hyperlegible Next\", \"Atkinson Hyperlegible\", sans-serif"),
    ("Adwaita Sans", "\"Adwaita Sans\", \"Inter\", sans-serif"),
    ("Source Sans 3", "\"Source Sans 3\", sans-serif"),
    ("Lexend", "\"Lexend\", sans-serif"),
    ("Literata (serif)", "\"Literata\", Georgia, serif"),
];

const PALETTE_CSS: &str = r#"
:root {
  --window-bg-color: #1e1e2e; --window-fg-color: #cdd6f4;
  --view-bg-color: #1e1e2e; --view-fg-color: #cdd6f4;
  --headerbar-bg-color: #181825; --headerbar-fg-color: #cdd6f4; --headerbar-backdrop-color: #181825;
  --sidebar-bg-color: #181825; --sidebar-fg-color: #cdd6f4; --sidebar-backdrop-color: #181825;
  --popover-bg-color: #313244; --popover-fg-color: #cdd6f4;
  --dialog-bg-color: #313244; --dialog-fg-color: #cdd6f4;
  --card-bg-color: #313244; --card-fg-color: #cdd6f4;
  --accent-bg-color: #cba6f7; --accent-fg-color: #11111b; --accent-color: #cba6f7;
}
textview.ctp, textview.ctp > text { background-color: #1e1e2e; color: #cdd6f4; }
textview.ctp > text > selection { background-color: #45475a; color: #cdd6f4; }
.toc row { padding: 3px 6px; min-height: 0; border-radius: 6px; }
.toc row label { font-size: 1.08em; }
.toc row label.l0 { font-weight: 650; font-size: 1.12em; color: #cdd6f4; }
.toc row label.l1 { color: #bac2de; }
.toc row label.l2 { color: #a6adc8; font-size: 1.0em; }
.toc row label.l3 { color: #9399b2; font-size: 0.96em; }
.toc-pane { background-color: #181825; box-shadow: 1px 0 0 #313244; }
.toc-handle { background: transparent; }
.toc-handle:hover { background-color: #45475a; }
.marks row { padding: 1px 6px; }
.toc row:selected { background-color: #313244; box-shadow: inset 3px 0 0 #cba6f7; }
.toc row:selected label { color: #cba6f7; font-weight: 650; }
.toc row button.arrow { min-width: 18px; min-height: 18px; padding: 0; margin: 0; color: #7f849c; }
.toc row .arrow-space { min-width: 18px; }
.ctp-status { color: #a6adc8; }
"#;

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub font: usize,
    pub size: f64,
    pub sidebar: bool,
    pub toc_width: i32,
    positions: HashMap<String, i32>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { font: 0, size: 19.0, sidebar: true, toc_width: 300, positions: HashMap::new() }
    }
}

/// The app used to be called ctp-reader: carry its settings and bookmarks over.
fn migrate_config() {
    let base = glib::user_config_dir();
    let (old, new) = (base.join("ctp-reader"), base.join("mocha-reader"));
    if old.is_dir() && !new.exists() && std::fs::create_dir_all(&new).is_ok() {
        for f in std::fs::read_dir(&old).into_iter().flatten().flatten() {
            let _ = std::fs::copy(f.path(), new.join(f.file_name()));
        }
    }
}

fn settings_path() -> std::path::PathBuf {
    glib::user_config_dir().join("mocha-reader").join("settings.json")
}

impl Settings {
    fn load() -> Settings {
        std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    fn save(&self) {
        let p = settings_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, j).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Bookmark {
    page: i32,
    label: String,
}

fn bookmarks_path() -> std::path::PathBuf {
    glib::user_config_dir().join("mocha-reader").join("bookmarks.json")
}

fn load_bookmarks(doc: &str) -> Vec<Bookmark> {
    let all: HashMap<String, Vec<Bookmark>> = std::fs::read(bookmarks_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    all.get(doc).cloned().unwrap_or_default()
}

fn save_bookmarks(doc: &str, marks: Vec<Bookmark>) {
    let p = bookmarks_path();
    let mut all: HashMap<String, Vec<Bookmark>> = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if marks.is_empty() {
        all.remove(doc);
    } else {
        all.insert(doc.to_string(), marks);
    }
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if let Ok(j) = serde_json::to_vec_pretty(&all) {
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, j).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

enum Msg {
    Meta { pages: i32, title: String },
    Outline(Vec<OutlineItem>, Vec<String>),
    Page(i32, layout::Page),
    Fig(usize, Option<FigImage>),
    Formula(usize, Formula),
    Failed(String),
}

struct FigReq {
    id: usize,
    page: i32,
    top: f64,
    bot: f64,
    x0: f64,
    x1: f64,
    scale: f64,
    max_w: f64,
    dev: f64,
    glyphs: Vec<layout::MathGlyph>,
}

#[derive(PartialEq, Clone, Copy)]
enum FigState {
    Empty,
    Requested,
    Loaded,
    Hidden,
    /// Drawn as text (kept: it costs nothing to keep).
    Formula,
}

struct FigSlot {
    page: i32,
    block: (f64, f64, f64, f64),
    /// Body text size of the figure's page: figures are drawn so their text matches the reading size.
    body: f64,
    pic: gtk::Picture,
    holder: gtk::Box,
    glyphs: Vec<layout::MathGlyph>,
    formula: Option<(gtk::DrawingArea, Rc<FormulaView>)>,
    state: FigState,
}

/// A formula drawn as text, in page points relative to its top-left corner.
pub struct FormulaView {
    f: Formula,
    x0: f64,
    top: f64,
    pub w: f64,
    pub h: f64,
    pub scale: Cell<f64>,
}

impl FormulaView {
    pub fn new(f: Formula) -> FormulaView {
        // Extent of the characters and rules, with a little room.
        let (mut x0, mut x1, mut top, mut bot) = (f64::MAX, f64::MIN, f64::MIN, f64::MAX);
        for g in &f.glyphs {
            let (gt, gb) = g.stretch.or(g.ink).unwrap_or((g.y + g.size * 0.78, g.y - g.size * 0.25));
            x0 = x0.min(g.x);
            x1 = x1.max(g.x + g.w);
            top = top.max(gt.max(g.y + g.size * 0.7));
            bot = bot.min(gb.min(g.y - g.size * 0.2));
        }
        for r in &f.rules {
            x0 = x0.min(r[0]);
            x1 = x1.max(r[2]);
            top = top.max(r[3]);
            bot = bot.min(r[1]);
        }
        let pad = 2.0;
        FormulaView { f, x0: x0 - pad, top: top + pad, w: x1 - x0 + 2.0 * pad, h: top - bot + 2.0 * pad, scale: Cell::new(1.0) }
    }
}

struct DocState {
    path: String,
    pages: i32,
    start: i32,
    jumped: bool,
    current: i32,
    /// Start of each page's "p. N" marker (right gravity: text inserted for the page before pushes it on).
    heads: Vec<gtk::TextMark>,
    /// Where each page's content goes: just after its marker (left gravity).
    slots: Vec<gtk::TextMark>,
    figs: Vec<FigSlot>,
    /// Printed page labels (for links from a printed table of contents).
    labels: Vec<String>,
    fig_tx: std::sync::mpsc::Sender<FigReq>,
}

struct TocRow {
    row: gtk::ListBoxRow,
    page: i32,
    parent: Option<usize>,
    arrow: Option<gtk::Button>,
    expanded: Cell<bool>,
    /// Expanded when the outline was built (the state it returns to when not the current section).
    default: bool,
    /// Toggled by hand: left alone by the follow-the-reader logic.
    manual: Cell<bool>,
}

/// The window around the tabs: header, tab bar, and what is shared by all documents.
struct Shell {
    window: adw::ApplicationWindow,
    header: adw::HeaderBar,
    tabs: adw::TabView,
    wins: RefCell<Vec<Rc<Win>>>,
    settings: Rc<RefCell<Settings>>,
    font_css: gtk::CssProvider,
    toc_slot: gtk::Box,
}

/// One document (a tab).
struct Win {
    window: adw::ApplicationWindow,
    tab: RefCell<Option<adw::TabPage>>,
    title: adw::WindowTitle,
    split: gtk::Overlay,
    side: gtk::Box,
    marks_list: gtk::ListBox,
    marks_add: gtk::Button,
    toc_btn: gtk::ToggleButton,
    toc: gtk::ListBox,
    toc_scroll: gtk::ScrolledWindow,
    toc_rows: RefCell<Vec<TocRow>>,
    stack: gtk::Stack,
    status: adw::StatusPage,
    scroller: gtk::ScrolledWindow,
    view: gtk::TextView,
    buf: gtk::TextBuffer,
    font_css: gtk::CssProvider,
    doc: RefCell<Option<DocState>>,
    settings: Rc<RefCell<Settings>>,
    generation: Cell<u64>,
    fig_update_queued: Cell<bool>,
    /// Bumped by each jump; a pending re-aim stops when it changes.
    /// Position being held after a jump: (offset in pixels, ticks left).
    hold: Cell<Option<(f64, u32)>>,
    hold_timer: Cell<bool>,
    margin_key: Cell<(i32, i32, i32, i32)>,
    margin_pending: Cell<bool>,
}

pub fn run() -> i32 {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    migrate_config();
    let settings = Rc::new(RefCell::new(Settings::load()));
    app.connect_startup(|app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        gtk::Window::set_default_icon_name(APP_ID);
        glib::set_application_name("Mocha Reader");
        let css = gtk::CssProvider::new();
        css.load_from_string(PALETTE_CSS);
        gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        app.set_accels_for_action("win.open", &["<Ctrl>o"]);
        app.set_accels_for_action("win.bigger", &["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"]);
        app.set_accels_for_action("win.smaller", &["<Ctrl>minus", "<Ctrl>KP_Subtract"]);
        app.set_accels_for_action("win.toc", &["F9"]);
        app.set_accels_for_action("win.new-tab", &["<Ctrl>t"]);
        app.set_accels_for_action("win.close-tab", &["<Ctrl>w"]);
        app.set_accels_for_action("win.bookmark", &["<Ctrl>d"]);
        app.set_accels_for_action("win.about", &["F1"]);
        app.set_accels_for_action("win.next-tab", &["<Ctrl>Tab", "<Ctrl>Page_Down"]);
        app.set_accels_for_action("win.prev-tab", &["<Ctrl><Shift>Tab", "<Ctrl>Page_Up"]);
        app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
    });
    let s = settings.clone();
    app.connect_activate(move |app| {
        let sh = Shell::get(app, &s);
        if sh.wins.borrow().is_empty() {
            sh.new_tab();
        }
        sh.window.present();
    });
    let s = settings.clone();
    app.connect_open(move |app, files, _| {
        let sh = Shell::get(app, &s);
        for f in files {
            if let Some(p) = f.path() {
                sh.open_path(&p.to_string_lossy());
            }
        }
        sh.window.present();
    });
    let code = app.run_with_args(&std::env::args().collect::<Vec<_>>());
    if code == glib::ExitCode::SUCCESS { 0 } else { 1 }
}

fn tag(buf: &gtk::TextBuffer, name: &str) -> gtk::TextTag {
    buf.tag_table().lookup(name).unwrap()
}

impl Shell {
    fn get(app: &adw::Application, settings: &Rc<RefCell<Settings>>) -> Rc<Shell> {
        if let Some(w) = app.active_window().or_else(|| app.windows().into_iter().next()) {
            if let Some(sh) = unsafe { w.data::<Rc<Shell>>("ctp-shell") } {
                return unsafe { sh.as_ref() }.clone();
            }
        }
        Shell::new(app, settings.clone())
    }

    fn new(app: &adw::Application, settings: Rc<RefCell<Settings>>) -> Rc<Shell> {
        let window = adw::ApplicationWindow::builder().application(app) .default_width(1100).default_height(860).maximized(true).title("Mocha Reader").build();
        let header = adw::HeaderBar::new();
        let toc_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header.pack_start(&toc_slot);
        let size_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        size_box.add_css_class("linked");
        let smaller = gtk::Button::builder().label("A−").tooltip_text("Smaller text (Ctrl+−)").action_name("win.smaller").build();
        let bigger = gtk::Button::builder().label("A+").tooltip_text("Bigger text (Ctrl++)").action_name("win.bigger").build();
        size_box.append(&smaller);
        size_box.append(&bigger);
        let menu = gio::Menu::new();
        menu.append(Some("About Mocha Reader"), Some("win.about"));
        let menu_btn = gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).tooltip_text("Main menu").primary(true).build();
        header.pack_end(&menu_btn);
        header.pack_end(&size_box);

        let tabs = adw::TabView::new();
        let bar = adw::TabBar::builder().view(&tabs).autohide(true).build();
        let plus = gtk::Button::builder().icon_name("tab-new-symbolic").tooltip_text("Open a PDF in a new tab (Ctrl+T)").action_name("win.new-tab").css_classes(["flat"]).build();
        bar.set_end_action_widget(Some(&plus));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.add_top_bar(&bar);
        tv.set_content(Some(&tabs));
        window.set_content(Some(&tv));

        let font_css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(&WidgetExt::display(&window), &font_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);

        let sh = Rc::new(Shell { window, header, tabs, wins: RefCell::new(vec![]), settings, font_css, toc_slot });
        unsafe {
            sh.window.set_data("ctp-shell", sh.clone());
        }
        sh.connect();
        sh
    }

    fn current(&self) -> Option<Rc<Win>> {
        let page = self.tabs.selected_page()?;
        self.wins.borrow().iter().find(|w| w.split.upcast_ref::<gtk::Widget>() == &page.child()).cloned()
    }

    fn new_tab(self: &Rc<Self>) -> Rc<Win> {
        let w = Win::new(self);
        let page = self.tabs.append(&w.split);
        page.set_title("New tab");
        *w.tab.borrow_mut() = Some(page.clone());
        self.wins.borrow_mut().push(w.clone());
        self.tabs.set_selected_page(&page);
        self.show_current();
        w
    }

    /// Open `path` in a tab: the one already showing it, an empty one, or a new one.
    fn open_path(self: &Rc<Self>, path: &str) {
        let existing = self.wins.borrow().iter().find(|w| w.doc.borrow().as_ref().is_some_and(|d| d.path == path)).cloned();
        if let Some(w) = existing {
            if let Some(p) = w.tab.borrow().as_ref() {
                self.tabs.set_selected_page(p);
            }
            return;
        }
        let w = match self.current() {
            Some(w) if w.doc.borrow().is_none() => w,
            _ => self.new_tab(),
        };
        w.open(path);
    }

    /// Put the current tab's title and contents button in the header.
    fn show_current(&self) {
        while let Some(c) = self.toc_slot.first_child() {
            self.toc_slot.remove(&c);
        }
        match self.current() {
            Some(w) => {
                self.toc_slot.append(&w.toc_btn);
                self.header.set_title_widget(Some(&w.title));
                let t = w.title.title();
                self.window.set_title(Some(if t.is_empty() { "Mocha Reader" } else { &t }));
                w.schedule_margins();
            }
            None => self.header.set_title_widget(None::<&gtk::Widget>),
        }
    }

    fn close_tab(&self, page: &adw::TabPage) {
        self.tabs.close_page(page);
    }

    fn choose_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("PDF documents"));
        filter.add_mime_type("application/pdf");
        filter.add_suffix("pdf");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Open a PDF").filters(&filters).modal(true).build();
        let sh = Rc::downgrade(self);
        dialog.open(Some(&self.window), None::<&gio::Cancellable>, move |res| {
            if let (Some(sh), Ok(f)) = (sh.upgrade(), res) {
                if let Some(p) = f.path() {
                    sh.open_path(&p.to_string_lossy());
                }
            }
        });
    }

    fn connect(self: &Rc<Self>) {
        let win = &self.window;
        // The sidebar follows the window width (maximized vs. half screen) when it crosses the
        // threshold; toggling by hand holds until the next crossing.
        {
            let sh = Rc::downgrade(self);
            let wide = std::cell::Cell::new(None::<bool>);
            win.add_tick_callback(move |window, _| {
                let w = window.width();
                if w > 0 {
                    let now = w >= WIDE;
                    if wide.replace(Some(now)).is_some_and(|before| before != now) {
                        if let Some(sh) = sh.upgrade() {
                            for win in sh.wins.borrow().iter() {
                                if win.toc_btn.is_sensitive() {
                                    win.toc_btn.set_active(now);
                                }
                            }
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let action = |name: &str, f: Box<dyn Fn(&Rc<Shell>)>| {
            let a = gio::SimpleAction::new(name, None);
            let sh = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                if let Some(sh) = sh.upgrade() {
                    f(&sh);
                }
            });
            win.add_action(&a);
        };
        action("open", Box::new(|sh| sh.choose_file()));
        action("about", Box::new(|sh| {
            let about = adw::AboutDialog::builder()
                .application_name("Mocha Reader")
                .application_icon(APP_ID)
                .version(VERSION)
                .developer_name("Mocha Reader")
                .comments("Read PDFs as reflowed text in Catppuccin colours.")
                .build();
            about.present(Some(&sh.window));
        }));
        action("new-tab", Box::new(|sh| sh.choose_file()));
        action("close-tab", Box::new(|sh| match sh.tabs.selected_page() {
            Some(p) => sh.close_tab(&p),
            None => sh.window.close(),
        }));
        action("next-tab", Box::new(|sh| {
            sh.tabs.select_next_page();
        }));
        action("prev-tab", Box::new(|sh| {
            sh.tabs.select_previous_page();
        }));
        action("bigger", Box::new(|sh| sh.resize(1.0)));
        action("smaller", Box::new(|sh| sh.resize(-1.0)));
        action("toc", Box::new(|sh| {
            if let Some(w) = sh.current() {
                if w.toc_btn.is_sensitive() {
                    w.toc_btn.set_active(!w.toc_btn.is_active());
                }
            }
        }));
        action("bookmark", Box::new(|sh| {
            if let Some(w) = sh.current() {
                w.toggle_bookmark();
            }
        }));

        let sh = Rc::downgrade(self);
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(sh) = sh.upgrade() {
                sh.show_current();
            }
        });
        let sh = Rc::downgrade(self);
        self.tabs.connect_close_page(move |tv, page| {
            if let Some(sh) = sh.upgrade() {
                let gone = {
                    let mut wins = sh.wins.borrow_mut();
                    wins.iter().position(|w| w.split.upcast_ref::<gtk::Widget>() == &page.child()).map(|i| wins.remove(i))
                };
                if let Some(w) = gone {
                    w.shut();
                }
                tv.close_page_finish(page, true);
                if tv.n_pages() == 0 {
                    sh.window.close();
                }
            }
            glib::Propagation::Stop
        });

        // Open PDFs dropped on the window.
        let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
        let sh = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(sh), Ok(f)) = (sh.upgrade(), value.get::<gio::File>()) else { return false };
            match f.path() {
                Some(p) => {
                    sh.open_path(&p.to_string_lossy());
                    true
                }
                None => false,
            }
        });
        self.window.add_controller(drop);

        let sh = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(sh) = sh.upgrade() {
                sh.settings.borrow().save();
                for w in sh.wins.borrow_mut().drain(..) {
                    w.shut();
                }
                unsafe {
                    let _ = sh.window.steal_data::<Rc<Shell>>("ctp-shell");
                }
            }
            glib::Propagation::Proceed
        });
    }

    fn resize(&self, d: f64) {
        {
            let mut s = self.settings.borrow_mut();
            s.size = (s.size + d).clamp(12.0, 32.0);
        }
        self.settings.borrow().save();
        self.restyle();
    }

    /// New font or size: every tab follows.
    fn restyle(&self) {
        let wins: Vec<_> = self.wins.borrow().clone();
        for w in wins {
            w.apply_size();
            w.reset_figs();
        }
    }
}

impl Win {
    fn new(shell: &Rc<Shell>) -> Rc<Win> {
        let (window, settings) = (shell.window.clone(), shell.settings.clone());
        let title = adw::WindowTitle::new("", "");
        let toc_btn = gtk::ToggleButton::builder().icon_name("sidebar-show-symbolic").tooltip_text("Contents (F9)").sensitive(false).build();

        let buf = gtk::TextBuffer::new(None);
        let view = gtk::TextView::builder()
            .buffer(&buf)
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(40)
            .bottom_margin(320)
            .left_margin(40)
            .right_margin(40)
            .build();
        view.add_css_class("ctp");
        let scroller = gtk::ScrolledWindow::builder().child(&view).hscrollbar_policy(gtk::PolicyType::External).build();

        let status = adw::StatusPage::builder()
            .icon_name("x-office-document-symbolic")
            .title("Mocha Reader")
            .description("Drop a PDF here, or press Ctrl+O")
            .build();
        status.add_css_class("ctp-status");
        let stack = gtk::Stack::new();
        stack.add_named(&status, Some("empty"));
        stack.add_named(&scroller, Some("doc"));

        let toc = gtk::ListBox::new();
        toc.add_css_class("navigation-sidebar");
        toc.add_css_class("toc");
        let toc_scroll = gtk::ScrolledWindow::builder().child(&toc).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        // Bookmarks sit above the contents.
        let marks_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        marks_list.add_css_class("navigation-sidebar");
        marks_list.add_css_class("toc");
        marks_list.add_css_class("marks");
        let none = gtk::Label::builder().label("No bookmarks yet (Ctrl+D)").xalign(0.0).margin_start(12).margin_top(2).margin_bottom(6).build();
        none.add_css_class("dim-label");
        marks_list.set_placeholder(Some(&none));
        let marks_add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("Bookmark this page (Ctrl+D)").css_classes(["flat", "circular"]).build();
        let marks_head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        marks_head.set_margin_start(12);
        marks_head.set_margin_end(4);
        let marks_title = gtk::Label::builder().label("Bookmarks").xalign(0.0).hexpand(true).build();
        marks_title.add_css_class("heading");
        marks_head.append(&marks_title);
        marks_head.append(&marks_add);
        let contents_title = gtk::Label::builder().label("Contents").xalign(0.0).margin_start(12).margin_top(8).margin_bottom(2).build();
        contents_title.add_css_class("heading");
        // The sidebar lies over the page (which isn't affected by it), with a handle on its edge
        // to make it wider or narrower. A scrolled window pins its width.
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inner.add_css_class("toc-pane");
        inner.append(&marks_head);
        inner.append(&marks_list);
        inner.append(&contents_title);
        inner.append(&toc_scroll);
        let outer = gtk::ScrolledWindow::builder()
            .child(&inner)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .min_content_width(settings.borrow().toc_width)
            .build();
        outer.set_size_request(settings.borrow().toc_width, -1);
        let handle = gtk::Box::new(gtk::Orientation::Vertical, 0);
        handle.set_width_request(8);
        handle.add_css_class("toc-handle");
        handle.set_cursor_from_name(Some("col-resize"));
        let side = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        side.set_halign(gtk::Align::Start);
        side.set_hexpand(false);
        side.append(&outer);
        side.append(&handle);
        side.set_visible(false);
        let split = gtk::Overlay::new();
        split.set_child(Some(&stack));
        split.add_overlay(&side);
        // Dragging the handle: the pointer's x in the split is the new width.
        let dragging = Rc::new(Cell::new(false));
        // (a drag gesture, not a click: a click gives up as soon as the pointer moves away)
        let press = gtk::GestureDrag::new();
        let d = dragging.clone();
        press.connect_drag_begin(move |_, _, _| d.set(true));
        let d = dragging.clone();
        press.connect_drag_end(move |_, _, _| d.set(false));
        handle.add_controller(press);
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (outer_c, st, ss) = (outer.clone(), settings.clone(), dragging.clone());
        motion.connect_motion(move |_, x, _| {
            if ss.get() {
                let w = (x as i32 - 4).clamp(180, 640);
                outer_c.set_min_content_width(w);
                outer_c.set_size_request(w, -1);
                st.borrow_mut().toc_width = w;
            }
        });
        split.add_controller(motion);

        let font_css = shell.font_css.clone();

        let w = Rc::new(Win {
            window,
            tab: RefCell::new(None),
            title,
            split,
            side,
            marks_list,
            marks_add,
            toc_btn,
            toc,
            toc_scroll,
            toc_rows: RefCell::new(vec![]),
            stack,
            status,
            scroller,
            view,
            buf,
            font_css,
            doc: RefCell::new(None),
            settings,
            generation: Cell::new(0),
            fig_update_queued: Cell::new(false),
            hold: Cell::new(None),
            hold_timer: Cell::new(false),
            margin_key: Cell::new((-1, -1, -1, -1)),
            margin_pending: Cell::new(false),
        });
        w.make_tags();
        w.apply_size();
        w.connect();
        w
    }

    fn make_tags(&self) {
        let t = self.buf.tag_table();
        let add = |tag: gtk::TextTag| {
            t.add(&tag);
        };
        add(gtk::TextTag::builder().name("p").line_height(1.6).build());
        add(gtk::TextTag::builder().name("quote").line_height(1.6).build());
        add(gtk::TextTag::builder().name("h1").scale(1.7).weight(650).foreground("#cba6f7").line_height(1.25).build());
        add(gtk::TextTag::builder().name("h2").scale(1.35).weight(650).foreground("#b4befe").line_height(1.25).build());
        add(gtk::TextTag::builder().name("h3").scale(1.12).weight(650).foreground("#b4befe").line_height(1.3).build());
        add(gtk::TextTag::builder().name("cap").scale(0.88).foreground("#a6adc8").line_height(1.5).build());
        add(gtk::TextTag::builder().name("fn").scale(0.85).foreground("#9399b2").line_height(1.5).build());
        add(gtk::TextTag::builder().name("pg").scale(0.72).family("JetBrains Mono").foreground("#6c7086").build());
        add(gtk::TextTag::builder().name("fig").justification(gtk::Justification::Center).build());
        add(gtk::TextTag::builder().name("mono").family("JetBrains Mono").scale(0.88).build());
        add(gtk::TextTag::builder().name("bold").weight(800).foreground("#f5e0dc").build());
        add(gtk::TextTag::builder().name("italic").style(gtk::pango::Style::Italic).foreground("#f5c2e7").build());
        add(gtk::TextTag::builder().name("sub").scale(0.72).rise(-3 * gtk::pango::SCALE).build());
        add(gtk::TextTag::builder().name("sup").scale(0.72).rise(6 * gtk::pango::SCALE).build());
        add(gtk::TextTag::builder().name("gap").scale(0.45).build());
        add(gtk::TextTag::builder().name("ex").line_height(1.5).build());
        add(gtk::TextTag::builder().name("exnum").foreground("#9399b2").font_features("tnum").build());
        add(gtk::TextTag::builder()
            .name("code")
            .family("JetBrains Mono")
            .scale(0.84)
            .line_height(1.35)
            .paragraph_background("#181825")
            .foreground("#cdd6f4")
            .wrap_mode(gtk::WrapMode::Char)
            .build());
        for d in 0..4 {
            add(gtk::TextTag::builder().name(format!("toc{d}")).line_height(1.35).build());
        }
        add(gtk::TextTag::builder().name("tocb").weight(650).foreground("#b4befe").build());
        add(gtk::TextTag::builder().name("tocnum").foreground("#7f849c").font_features("tnum").build());
        add(gtk::TextTag::builder().name("link").foreground("#89b4fa").underline(gtk::pango::Underline::Single).build());
    }

    /// Font, size and the spacing that depends on them.
    fn apply_size(&self) {
        let (font, size) = {
            let s = self.settings.borrow();
            (FONTS[0].1, s.size)
        };
        self.font_css.load_from_string(&format!("textview.ctp {{ font-family: {font}; font-size: {size}px; }}"));
        let px = |em: f64| (em * size).round() as i32;
        let set = |name: &str, above: f64, below: f64| {
            let t = tag(&self.buf, name);
            t.set_pixels_above_lines(px(above));
            t.set_pixels_below_lines(px(below));
        };
        set("p", 0.0, 0.85);
        set("quote", 0.0, 0.85);
        set("h1", 1.6, 0.55);
        set("h2", 1.4, 0.5);
        set("h3", 1.1, 0.45);
        set("cap", 0.0, 1.3);
        set("fn", 0.0, 0.5);
        set("pg", 1.6, 0.9);
        set("fig", 0.8, 0.6);
        set("ex", 0.0, 0.45);
        set("code", 0.0, 0.0);
        for d in 0..4 {
            set(&format!("toc{d}"), 0.0, 0.18);
        }
        set("tocb", 0.55, 0.18);
        // Script offsets follow the text size.
        tag(&self.buf, "sub").set_rise((-0.22 * size * gtk::pango::SCALE as f64) as i32);
        tag(&self.buf, "sup").set_rise((0.38 * size * gtk::pango::SCALE as f64) as i32);
        self.update_margins();
    }

    /// Keep lines at a comfortable length (about 70 characters), centred.
    fn update_margins(&self) {
        let width = self.split.width() as f64;
        let view_w = self.scroller.width() as f64;
        let size = self.settings.borrow().size;
        // The sidebar lies over the page, so the text is simply centred.
        let free = ((width - size * 34.0) / 2.0).max(0.0);
        let (ml, mr) = (free.max(28.0) as i32, free.max(28.0) as i32);
        let col = (view_w as i32 - ml - mr).max(200);
        // Changing a margin or a tag lays the whole text out again: only when something changed.
        let key = (ml, mr, col, size as i32);
        if self.margin_key.replace(key) == key {
            return;
        }
        if self.view.left_margin() != ml || self.view.right_margin() != mr {
            self.view.set_left_margin(ml);
            self.view.set_right_margin(mr);
        }
        // Tag margins replace the view's, so indented paragraphs are set relative to it.
        let em = |e: f64| (e * size).round() as i32;
        let t = |n: &str| tag(&self.buf, n);
        t("quote").set_left_margin(ml + em(1.8));
        t("ex").set_left_margin(ml + em(2.6));
        t("ex").set_indent(-em(2.6));
        t("code").set_left_margin(ml + em(0.9));
        t("code").set_right_margin(mr + em(0.4));
        // Page numbers of a printed contents page, right-aligned at the column's edge.
        for d in 0..4 {
            let tt = t(&format!("toc{d}"));
            tt.set_left_margin(ml + em(1.3 * d as f64));
            let mut tabs = gtk::pango::TabArray::new(1, true);
            tabs.set_tab(0, gtk::pango::TabAlign::Right, col - 2 - em(1.3 * d as f64));
            tt.set_tabs(Some(&tabs));
        }
    }

    /// After a resize: once, when it has settled (laying the text out again takes a while).
    fn schedule_margins(self: &Rc<Self>) {
        if self.margin_pending.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(w) = w.upgrade() {
                w.margin_pending.set(false);
                w.update_margins();
            }
        });
    }

    fn content_width(&self) -> f64 {
        let size = self.settings.borrow().size;
        let w = self.scroller.width() as f64 - 56.0;
        if w > 100.0 { w.min(size * 34.0) } else { size * 34.0 }
    }

    fn connect(self: &Rc<Self>) {
        self.toc_btn.bind_property("active", &self.side, "visible").bidirectional().build();
        let w = Rc::downgrade(self);
        self.marks_add.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.toggle_bookmark();
            }
        });
        let w = Rc::downgrade(self);
        self.marks_list.connect_row_activated(move |_, row| {
            let Some(w) = w.upgrade() else { return };
            let (page, label): (i32, String) = unsafe { (row.data::<i32>("page").map_or(1, |p| *p.as_ref()), row.data::<String>("label").map_or(String::new(), |t| t.as_ref().clone())) };
            w.go_to(page, if label.is_empty() { None } else { Some(&label) });
        });
        let w = Rc::downgrade(self);
        self.scroller.hadjustment().connect_page_size_notify(move |_| {
            // Not during size allocation (that breaks the text view's layout pass), and once.
            if let Some(w) = w.upgrade() {
                w.schedule_margins();
            }
        });
        let w = Rc::downgrade(self);
        self.scroller.vadjustment().connect_value_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.on_scroll();
            }
        });

        // Reader input ends a held position.
        let sc = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let w = Rc::downgrade(self);
        sc.connect_scroll(move |_, _, _| {
            if let Some(w) = w.upgrade() {
                w.release();
            }
            glib::Propagation::Proceed
        });
        sc.set_propagation_phase(gtk::PropagationPhase::Capture);
        self.scroller.add_controller(sc);
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, _, _, _| {
            if let Some(w) = w.upgrade() {
                w.release();
            }
            glib::Propagation::Proceed
        });
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        self.view.add_controller(keys);

        // Links: click to open, pointer cursor on hover.
        let click = gtk::GestureClick::new();
        let w = Rc::downgrade(self);
        click.connect_released(move |_, _, x, y| {
            let Some(w) = w.upgrade() else { return };
            if w.buf.has_selection() {
                return;
            }
            if let Some(url) = w.link_at(x, y) {
                gtk::UriLauncher::new(&url).launch(Some(&w.window), None::<&gio::Cancellable>, |_| {});
            } else if let Some((page, title)) = w.toc_at(x, y) {
                w.go_to(page, Some(&title));
            }
        });
        self.view.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let w = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(w) = w.upgrade() else { return };
            let over = w.link_at(x, y).is_some() || w.toc_at(x, y).is_some();
            w.view.set_cursor_from_name(Some(if over { "pointer" } else { "text" }));
        });
        self.view.add_controller(motion);

        let w = Rc::downgrade(self);
        self.toc.connect_row_activated(move |_, row| {
            let Some(w) = w.upgrade() else { return };
            let (page, title): (i32, String) = unsafe {
                (row.data::<i32>("page").map_or(1, |p| *p.as_ref()), row.data::<String>("title").map_or(String::new(), |t| t.as_ref().clone()))
            };
            w.go_to(page, Some(&title));
            // (On a narrow window the contents cover the text: get out of the way.)
            if w.window.width() < 760 {
                w.toc_btn.set_active(false);
            }
        });

    }

    /// The tab is closing: stop its work and drop its document.
    fn shut(&self) {
        self.doc.borrow_mut().take();
        self.generation.set(self.generation.get() + 1);
    }

    fn link_at(&self, x: f64, y: f64) -> Option<String> {
        let (bx, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let it = self.view.iter_at_location(bx, by)?;
        let link = tag(&self.buf, "link");
        if !it.has_tag(&link) {
            return None;
        }
        let mut s = it;
        if !s.starts_tag(Some(&link)) {
            s.backward_to_tag_toggle(Some(&link));
        }
        let mut e = it;
        e.forward_to_tag_toggle(Some(&link));
        Some(self.buf.text(&s, &e, false).to_string())
    }

    /// A line of a printed table of contents under the pointer: (page index, title).
    fn toc_at(&self, x: f64, y: f64) -> Option<(i32, String)> {
        let (bx, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let it = self.view.iter_at_location(bx, by)?;
        if !(0..4).any(|d| it.has_tag(&tag(&self.buf, &format!("toc{d}")))) {
            return None;
        }
        let mut s = it;
        s.set_line_offset(0);
        let mut e = s;
        e.forward_to_line_end();
        let line = self.buf.text(&s, &e, false).to_string();
        let (title, num) = line.rsplit_once('\t')?;
        let d = self.doc.borrow();
        let d = d.as_ref()?;
        let here = Self::page_at_offset(d, &self.buf, it.offset());
        let num = num.trim();
        // Labels can repeat (front matter); take the first match after the contents page.
        let pos = |from: usize| d.labels.iter().skip(from).position(|l| l == num).map(|p| (p + from) as i32 + 1);
        let page = pos(here as usize).or_else(|| pos(0)).or_else(|| num.parse().ok().filter(|&n: &i32| n >= 1 && n <= d.pages))?;
        Some((page, title.trim().to_string()))
    }

    /// Figures are rendered for the text size; redraw them after it changes.
    fn reset_figs(self: &Rc<Self>) {
        self.refresh_formulas();
        if let Ok(mut d) = self.doc.try_borrow_mut() {
            if let Some(d) = d.as_mut() {
                for f in d.figs.iter_mut().filter(|f| f.state == FigState::Loaded || f.state == FigState::Requested) {
                    f.state = FigState::Empty;
                }
            }
        }
        self.queue_fig_update();
    }

    // ---- loading -------------------------------------------------------------------------

    fn open(self: &Rc<Self>, path: &str) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.doc.borrow_mut().take();
        self.buf.set_text("");
        while let Some(r) = self.toc.row_at_index(0) {
            self.toc.remove(&r);
        }
        self.toc_rows.borrow_mut().clear();
        self.toc_btn.set_sensitive(false);
        self.toc_btn.set_active(false);
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.set_name(&name);
        self.title.set_subtitle("");
        self.stack.set_visible_child_name("doc");

        let start = self.settings.borrow().positions.get(path).copied().unwrap_or(1).max(1);
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let (fig_tx, fig_rx) = std::sync::mpsc::channel::<FigReq>();

        // Text: start page to the end, then back towards page 1. A paragraph cut by a page
        // break is joined while reading forward (each page is sent once the next one is read).
        {
            let tx = tx.clone();
            let path = path.to_string();
            std::thread::spawn(move || {
                let doc = match pdf::open(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = tx.send_blocking(Msg::Failed(e));
                        return;
                    }
                };
                let n = doc.n_pages();
                let title = doc.title().map(|t| t.trim().to_string()).unwrap_or_default();
                if tx.send_blocking(Msg::Meta { pages: n, title }).is_err() {
                    return;
                }
                let start = start.min(n.max(1));
                // Without an outline, the contents are built from the headings as pages are read.
                let mut no_outline = false;
                let mut heads: Vec<(i32, Vec<(u8, String)>)> = vec![];
                let mut labels: Vec<String> = vec![];
                let mut held: Option<(i32, layout::Page)> = None;
                for k in start..=n {
                    let Some(page) = doc.page(k - 1) else { continue };
                    let mut p = layout::page(&page);
                    heads.push((k, layout::page_headings(&p)));
                    if let Some((hk, mut hp)) = held.take() {
                        layout::merge(&mut hp, &mut p);
                        if tx.send_blocking(Msg::Page(hk, hp)).is_err() {
                            return;
                        }
                    }
                    held = Some((k, p));
                    if k == start {
                        // Don't make the first page wait for the outline.
                        labels = (0..n).map(|i| doc.page(i).and_then(|p| p.label()).map(|l| l.to_string()).unwrap_or_default()).collect();
                        let outline = pdf::outline(&doc);
                        no_outline = outline.is_empty();
                        let _ = tx.send_blocking(Msg::Outline(outline, labels.clone()));
                    }
                }
                if let Some((hk, hp)) = held {
                    if tx.send_blocking(Msg::Page(hk, hp)).is_err() {
                        return;
                    }
                }
                for k in (1..start).rev() {
                    let Some(page) = doc.page(k - 1) else { continue };
                    let p = layout::page(&page);
                    heads.push((k, layout::page_headings(&p)));
                    if tx.send_blocking(Msg::Page(k, p)).is_err() {
                        return;
                    }
                }
                if no_outline {
                    heads.sort_by_key(|h| h.0);
                    let _ = tx.send_blocking(Msg::Outline(layout::headings_outline(&heads), labels));
                }
            });
        }
        // Figures: rendered on request (when they come near the screen), on their own document.
        {
            let path = path.to_string();
            std::thread::spawn(move || {
                let Ok(doc) = pdf::open(&path) else { return };
                let mut r = pdf::FigRenderer::new(doc);
                while let Ok(q) = fig_rx.recv() {
                        let msg = match r.formula(q.page, q.top, q.bot, q.x0, q.x1, &q.glyphs) {
                        Some(f) => Msg::Formula(q.id, f),
                        None => Msg::Fig(q.id, r.render(q.page, q.top, q.bot, q.x0, q.x1, q.scale, q.max_w, q.dev)),
                    };
                    if tx.send_blocking(msg).is_err() {
                        return;
                    }
                }
            });
        }

        *self.doc.borrow_mut() = Some(DocState {
            path: path.to_string(),
            pages: 0,
            start,
            jumped: false,
            current: start,
            heads: vec![],
            slots: vec![],
            figs: vec![],
            labels: vec![],
            fig_tx,
        });

        self.refresh_bookmarks();

        // Debugging aid: MOCHA_SNAP=out.png [MOCHA_SNAP_DY=pixels] saves the view a few seconds in.
        if let Some(out) = std::env::var_os("MOCHA_SNAP") {
            let w = Rc::downgrade(self);
            let dy: f64 = std::env::var("MOCHA_SNAP_DY").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            glib::timeout_add_local_once(std::time::Duration::from_millis(3000), move || {
                let Some(w) = w.upgrade() else { return };
                w.release();
                let adj = w.scroller.vadjustment();
                eprintln!("snap: before {} ({})", adj.value(), w.title.subtitle());
                match std::env::var("MOCHA_SNAP_FIND") {
                    Ok(find) => {
                        let from = w.buf.mark("jump").map_or(w.buf.start_iter(), |m| w.buf.iter_at_mark(&m));
                        if let Some((it, _)) = from.forward_search(&find, gtk::TextSearchFlags::CASE_INSENSITIVE, None) {
                            w.hold_at(&it, -dy);
                        }
                    }
                    Err(_) => adj.set_value(adj.value() + dy),
                }
                w.queue_fig_update();
                let mut tries = 0;
                glib::timeout_add_local(std::time::Duration::from_millis(1500), move || {
                    tries += 1;
                    eprintln!("snap: at {} ({})", w.scroller.vadjustment().value(), w.title.subtitle());
                    let (wd, ht) = (w.scroller.width() as f64, w.scroller.height() as f64);
                    let paint = gtk::WidgetPaintable::new(Some(&w.scroller));
                    let snap = gtk::Snapshot::new();
                    paint.snapshot(&snap, wd, ht);
                    match (snap.to_node(), w.window.renderer()) {
                        (Some(node), Some(r)) => {
                            eprintln!("snapshot {:?}", r.render_texture(node, None).save_to_png(&out));
                            glib::ControlFlow::Break
                        }
                        _ if tries < 6 => glib::ControlFlow::Continue,
                        _ => {
                            eprintln!("snapshot failed");
                            glib::ControlFlow::Break
                        }
                    }
                });
            });
        }
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(w) = w.upgrade() else { break };
                if w.generation.get() != generation {
                    break;
                }
                w.handle(msg);
            }
        });
    }

    fn handle(self: &Rc<Self>, msg: Msg) {
        if std::env::var_os("MOCHA_DEBUG").is_some() {
            eprintln!("msg {}", match &msg { Msg::Meta { pages, .. } => format!("meta {pages}"), Msg::Outline(o, _) => format!("outline {}", o.len()), Msg::Page(n, p) => format!("page {n} ({} blocks)", p.blocks.len()), Msg::Fig(i, f) => format!("fig {i} {}", f.is_some()), Msg::Formula(i, _) => format!("formula {i}"), Msg::Failed(e) => e.clone() });
        }
        match msg {
            Msg::Failed(e) => {
                self.doc.borrow_mut().take();
                self.status.set_title("Could not open this file");
                self.status.set_description(Some(&glib::markup_escape_text(&e)));
                self.stack.set_visible_child_name("empty");
            }
            Msg::Meta { pages, title } => {
                if !title.is_empty() {
                    self.set_name(&title);
                }
                self.build_skeleton(pages);
            }
            Msg::Outline(items, labels) => {
                if let Some(d) = self.doc.borrow_mut().as_mut() {
                    d.labels = labels;
                }
                self.build_outline(items);
            }
            Msg::Page(n, page) => self.insert_page(n, page),
            Msg::Fig(id, img) => self.set_figure(id, img),
            Msg::Formula(id, f) => self.set_formula(id, f),
        }
    }

    /// One "p. N" marker line per page; page content is inserted after its marker as it arrives.
    fn build_skeleton(&self, pages: i32) {
        let mut d = self.doc.borrow_mut();
        let Some(d) = d.as_mut() else { return };
        d.pages = pages;
        d.start = d.start.min(pages.max(1));
        d.current = d.start;
        let pg = tag(&self.buf, "pg");
        let mut it = self.buf.end_iter();
        for k in 1..=pages {
            self.buf.insert_with_tags(&mut it, &format!("p. {k}\n"), &[&pg]);
        }
        for k in 0..pages {
            let at = self.buf.iter_at_line(k).unwrap_or(self.buf.end_iter());
            d.heads.push(self.buf.create_mark(None, &at, false));
            let after = self.buf.iter_at_line(k + 1).unwrap_or(self.buf.end_iter());
            d.slots.push(self.buf.create_mark(None, &after, true));
        }
        self.set_page_label(d.start, pages);
    }

    fn build_outline(self: &Rc<Self>, items: Vec<OutlineItem>) {
        if items.is_empty() {
            return;
        }
        // Parents and whether each entry has children.
        let mut parents = Vec::with_capacity(items.len());
        let mut stack: Vec<usize> = vec![];
        for (i, it) in items.iter().enumerate() {
            while stack.last().is_some_and(|&p| items[p].level >= it.level) {
                stack.pop();
            }
            parents.push(stack.last().copied());
            stack.push(i);
        }
        let mut has_kids = vec![false; items.len()];
        for p in parents.iter().flatten() {
            has_kids[*p] = true;
        }
        // Open as many levels as fit in about 40 rows.
        let count = |lvl: u32| items.iter().filter(|it| it.level <= lvl).count();
        let open_upto = (0..3).take_while(|&l| count(l + 1) <= 40).last().map_or(-1, |l| l as i32);

        let mut rows = Vec::with_capacity(items.len());
        for (i, it) in items.iter().enumerate() {
            let hb = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            hb.set_margin_start(it.level as i32 * 12);
            let arrow = if has_kids[i] {
                let b = gtk::Button::builder().icon_name("pan-end-symbolic").css_classes(["flat", "arrow"]).valign(gtk::Align::Center).build();
                let w = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(w) = w.upgrade() {
                        {
                            let rows = w.toc_rows.borrow();
                            let r = &rows[i];
                            r.expanded.set(!r.expanded.get());
                            r.manual.set(true);
                        }
                        w.refresh_toc();
                    }
                });
                hb.append(&b);
                Some(b)
            } else {
                let sp = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                sp.add_css_class("arrow-space");
                hb.append(&sp);
                None
            };
            let label = gtk::Label::builder().label(&it.title).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
            label.add_css_class(&format!("l{}", it.level.min(3)));
            label.set_tooltip_text(Some(&it.title));
            hb.append(&label);
            let row = gtk::ListBoxRow::builder().child(&hb).build();
            unsafe {
                row.set_data("page", it.page);
                row.set_data("title", it.title.clone());
            }
            self.toc.append(&row);
            let default = (it.level as i32) <= open_upto;
            rows.push(TocRow { row, page: it.page, parent: parents[i], arrow, expanded: Cell::new(default), default, manual: Cell::new(false) });
        }
        *self.toc_rows.borrow_mut() = rows;
        self.refresh_toc();
        self.toc_btn.set_sensitive(true);
        // Contents are open by default (unless the window is too narrow for them).
        self.toc_btn.set_active(self.window.width() >= WIDE || self.window.width() == 0);
        let cur = self.doc.borrow().as_ref().map(|d| d.current);
        if let Some(p) = cur {
            self.follow_toc(p);
            let pages = self.doc.borrow().as_ref().map_or(0, |d| d.pages);
            self.set_page_label(p, pages);
        }
    }

    fn set_name(&self, name: &str) {
        self.title.set_title(name);
        if let Some(t) = self.tab.borrow().as_ref() {
            t.set_title(name);
            if t.is_selected() {
                self.window.set_title(Some(name));
            }
        }
    }

    // ---- bookmarks -----------------------------------------------------------------------

    /// Subtitle: the current chapter, then "Page x of y".
    fn set_page_label(&self, page: i32, pages: i32) {
        let sec = self.section_at(page);
        let sec = sec.trim();
        self.title.set_subtitle(&if sec.is_empty() { format!("Page {page} of {pages}") } else { format!("{sec} · Page {page} of {pages}") });
    }

    fn section_at(&self, page: i32) -> String {
        let rows = self.toc_rows.borrow();
        rows.iter()
            .rposition(|r| r.page <= page)
            .map(|i| unsafe { rows[i].row.data::<String>("title").map(|t| t.as_ref().clone()).unwrap_or_default() })
            .unwrap_or_default()
    }

    fn toggle_bookmark(self: &Rc<Self>) {
        let Some((path, page)) = self.doc.borrow().as_ref().map(|d| (d.path.clone(), d.current)) else { return };
        let mut marks = load_bookmarks(&path);
        if let Some(i) = marks.iter().position(|m| m.page == page) {
            marks.remove(i);
        } else {
            marks.push(Bookmark { page, label: self.section_at(page) });
            marks.sort_by_key(|m| m.page);
        }
        save_bookmarks(&path, marks);
        self.refresh_bookmarks();
    }

    /// The bookmarks list in the sidebar, from the saved ones.
    fn refresh_bookmarks(self: &Rc<Self>) {
        while let Some(r) = self.marks_list.row_at_index(0) {
            self.marks_list.remove(&r);
        }
        let Some(path) = self.doc.borrow().as_ref().map(|d| d.path.clone()) else { return };
        for m in load_bookmarks(&path) {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            let text = if m.label.is_empty() { format!("Page {}", m.page) } else { format!("{} · p. {}", m.label, m.page) };
            let l = gtk::Label::builder().label(&text).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).tooltip_text(&text).build();
            l.add_css_class("l1");
            let del = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular"]).tooltip_text("Remove bookmark").valign(gtk::Align::Center).build();
            let (w, path, page) = (Rc::downgrade(self), path.clone(), m.page);
            del.connect_clicked(move |_| {
                let mut all = load_bookmarks(&path);
                all.retain(|b| b.page != page);
                save_bookmarks(&path, all);
                if let Some(w) = w.upgrade() {
                    w.refresh_bookmarks();
                }
            });
            line.append(&l);
            line.append(&del);
            let row = gtk::ListBoxRow::builder().child(&line).build();
            unsafe {
                row.set_data("page", m.page);
                row.set_data("label", m.label.clone());
            }
            self.marks_list.append(&row);
        }
    }

    /// A row is shown when all its ancestors are expanded.
    fn refresh_toc(&self) {
        let rows = self.toc_rows.borrow();
        let mut vis = vec![true; rows.len()];
        for (i, r) in rows.iter().enumerate() {
            vis[i] = r.parent.is_none_or(|p| vis[p] && rows[p].expanded.get());
            r.row.set_visible(vis[i]);
            if let Some(a) = &r.arrow {
                a.set_icon_name(if r.expanded.get() { "pan-down-symbolic" } else { "pan-end-symbolic" });
            }
        }
    }

    /// Highlight the section being read, opening its parents (and closing the ones opened
    /// for the previous section).
    fn follow_toc(self: &Rc<Self>, page: i32) {
        let target = {
            let rows = self.toc_rows.borrow();
            if rows.is_empty() {
                return;
            }
            let Some(cur) = rows.iter().rposition(|r| r.page <= page) else { return };
            let mut anc = vec![false; rows.len()];
            let mut p = rows[cur].parent;
            while let Some(i) = p {
                anc[i] = true;
                p = rows[i].parent;
            }
            for (i, r) in rows.iter().enumerate() {
                if !r.manual.get() && r.arrow.is_some() {
                    r.expanded.set(r.default || anc[i]);
                }
                if anc[i] {
                    r.expanded.set(true);
                }
            }
            rows[cur].row.clone()
        };
        self.refresh_toc();
        if self.toc.selected_row().as_ref() != Some(&target) {
            self.toc.select_row(Some(&target));
        }
        // Scroll it into view once the rows have been laid out again.
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(w) = w.upgrade() else { return };
            if !w.side.is_visible() {
                return;
            }
            let Some(b) = target.compute_bounds(&w.toc) else { return };
            let adj = w.toc_scroll.vadjustment();
            let (y, h) = (b.y() as f64, b.height() as f64);
            if y < adj.value() || y + h > adj.value() + adj.page_size() {
                adj.set_value((y - adj.page_size() / 3.0).max(0.0));
            }
        });
    }

    fn insert_page(self: &Rc<Self>, n: i32, page: layout::Page) {
        let jump;
        let mut keep: Option<(i32, f64)> = None;
        let mut keep_mark: Option<gtk::TextMark> = None;
        {
            let mut d = self.doc.borrow_mut();
            let Some(d) = d.as_mut() else { return };
            let Some(slot) = d.slots.get((n - 1) as usize) else { return };
            // Inserting above what's on screen: keep the top line where it is.
            if d.jumped && n < d.current && self.hold.get().is_none() {
                let adj = self.scroller.vadjustment();
                let (top, ty) = self.view.line_at_y(adj.value() as i32);
                keep = Some((top.offset(), adj.value() - ty as f64));
            }
            if let Some((off, _)) = keep {
                keep_mark = Some(self.buf.create_mark(None, &self.buf.iter_at_offset(off), false));
            }
            let mut it = self.buf.iter_at_mark(slot);
            let from = it.offset();
            // Figures are drawn so their lettering matches the reading text size (narrower than the column).
            let body = if page.body > 3.0 { page.body } else { 10.0 };
            for b in &page.blocks {
                self.insert_block(&mut it, b, n, body, d);
            }
            // Text inserted inside the run of page markers would inherit their style.
            self.buf.remove_tag(&tag(&self.buf, "pg"), &self.buf.iter_at_offset(from), &it);
            jump = !d.jumped && n == d.start;
            if jump {
                d.jumped = true;
            }
        }
        if jump {
            self.go_to(n, None);
        } else if let (Some((_, delta)), Some(m)) = (keep, keep_mark.as_ref()) {
            self.hold_at(&self.buf.iter_at_mark(m), delta);
        } else if self.hold.get().is_some() {
            // Still settling after a jump: keep re-aiming a little longer.
            if let Some((delta, _)) = self.hold.get() {
                self.hold.set(Some((delta, 15)));
            }
            self.aim();
        }
        if let Some(m) = keep_mark {
            self.buf.delete_mark(&m);
        }
        self.queue_fig_update();
    }

    fn fig_scale(&self, body: f64) -> f64 {
        (self.settings.borrow().size / body).clamp(0.6, 2.6)
    }

    fn insert_block(&self, it: &mut gtk::TextIter, b: &Block, page: i32, body: f64, d: &mut DocState) {
        let tags_of = |kind: &str, st: &layout::Style| {
            let mut tags = vec![kind.to_string()];
            if st.mono && kind != "code" {
                tags.push("mono".into());
            }
            if st.bold && !kind.starts_with('h') {
                tags.push("bold".into());
            }
            if st.italic {
                tags.push("italic".into());
            }
            if st.sub {
                tags.push("sub".into());
            } else if st.sup {
                tags.push("sup".into());
            }
            tags
        };
        let ins = |it: &mut gtk::TextIter, t: &str, tags: &[String]| {
            let tags: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
            self.buf.insert_with_tags_by_name(it, t, &tags);
        };
        match b.kind {
            Kind::Fig => {
                let start = it.offset();
                let anchor = self.buf.create_child_anchor(it);
                let pic = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).build();
                let w = (b.x1 - b.x0).max(10.0);
                let s = self.fig_scale(body).min(self.content_width() / w);
                pic.set_size_request((w * s * 0.85) as i32, ((b.top - b.bot + 4.0) * s).round() as i32);
                let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
                holder.append(&pic);
                self.view.add_child_at_anchor(&holder, &anchor);
                self.buf.insert(it, "\n");
                self.buf.apply_tag(&tag(&self.buf, "fig"), &self.buf.iter_at_offset(start), it);
                d.figs.push(FigSlot { page, block: (b.top, b.bot, b.x0, b.x1), body, pic, holder, glyphs: b.glyphs.clone(), formula: None, state: FigState::Empty });
                return;
            }
            Kind::Code => {
                // Each source line is its own paragraph, so the shaded background runs as one box;
                // thin unshaded lines keep it apart from the text around it.
                ins(it, "\n", &["gap".into()]);
                let start = it.offset();
                for r in &b.runs {
                    ins(it, &r.t, &tags_of("code", &r.st));
                }
                // No empty shaded lines at the ends.
                let mut e = *it;
                while e.offset() > start && e.backward_char() && e.char() == '\n' {}
                if e.offset() >= start && e.char() != '\n' {
                    e.forward_char();
                }
                if e.offset() < it.offset() {
                    self.buf.delete(&mut e, it);
                }
                ins(it, "\n", &["code".into()]);
                ins(it, "\n", &["gap".into()]);
                return;
            }
            Kind::Toc(depth) => {
                let kind = format!("toc{}", depth.min(3));
                let mut tags_line = vec![kind.clone()];
                if b.indent {
                    tags_line.push("tocb".into());
                }
                for r in &b.runs {
                    let mut t = tags_of(&kind, &r.st);
                    if b.indent {
                        t.push("tocb".into());
                    }
                    ins(it, r.t.trim_end_matches('\n'), &t);
                }
                if !b.aside.is_empty() {
                    ins(it, "\t", &tags_line);
                    let mut t = tags_line.clone();
                    t.push("tocnum".into());
                    ins(it, &b.aside, &t);
                }
                ins(it, "\n", &tags_line);
                return;
            }
            _ => {}
        }
        let kind = match b.kind {
            Kind::H(1) => "h1",
            Kind::H(2) => "h2",
            Kind::H(_) => "h3",
            Kind::Cap => "cap",
            Kind::Fn => "fn",
            Kind::Ex => "ex",
            Kind::P if b.quote => "quote",
            _ => "p",
        };
        let n_runs = b.runs.len();
        for (i, r) in b.runs.iter().enumerate() {
            let mut t = r.t.as_str();
            if i == 0 {
                t = t.trim_start();
                // "(1.2) It was…": the number dimmed, then a tab to the hanging indent.
                if kind == "ex" {
                    if let Some(close) = t.find(')').filter(|&c| t.starts_with('(') && c < 10) {
                        let mut tg = tags_of(kind, &r.st);
                        tg.push("exnum".into());
                        ins(it, &t[..=close], &tg);
                        ins(it, "\t", &[kind.to_string()]);
                        t = t[close + 1..].trim_start();
                    }
                }
            }
            if i + 1 == n_runs {
                t = t.trim_end();
            }
            for (seg, url) in layout::split_urls(t) {
                let mut tags = tags_of(kind, &r.st);
                if url {
                    tags.push("link".into());
                }
                ins(it, seg, &tags);
            }
        }
        self.buf.insert_with_tags_by_name(it, "\n", &[kind]);
    }

    // ---- position & figures --------------------------------------------------------------

    fn page_at_offset(d: &DocState, buf: &gtk::TextBuffer, off: i32) -> i32 {
        let (mut lo, mut hi) = (0usize, d.heads.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if buf.iter_at_mark(&d.heads[mid]).offset() <= off {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo as i32 + 1
    }

    fn page_at_y(&self, d: &DocState, y: f64) -> i32 {
        let (it, _) = self.view.line_at_y(y as i32);
        Self::page_at_offset(d, &self.buf, it.offset())
    }

    fn on_scroll(self: &Rc<Self>) {
        let adj = self.scroller.vadjustment();
        let (page, pages, path) = {
            let Ok(mut d) = self.doc.try_borrow_mut() else { return };
            let Some(d) = d.as_mut() else { return };
            if d.heads.is_empty() || !d.jumped {
                return;
            }
            let p = self.page_at_y(d, adj.value() + adj.page_size() * 0.3);
            if p == d.current {
                // (queue_fig_update doesn't touch the document state.)
                self.queue_fig_update();
                return;
            }
            d.current = p;
            (p, d.pages, d.path.clone())
        };
        self.set_page_label(page, pages);
        self.settings.borrow_mut().positions.insert(path, page);
        self.follow_toc(page);
        self.queue_fig_update();
    }

    fn queue_fig_update(self: &Rc<Self>) {
        if self.fig_update_queued.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            if let Some(w) = w.upgrade() {
                w.fig_update_queued.set(false);
                w.update_figs();
            }
        });
    }

    /// Render figures near the screen; drop the ones far away (memory).
    fn update_figs(&self) {
        let adj = self.scroller.vadjustment();
        let dev = self.view.scale_factor().max(1) as f64;
        let max_w = self.content_width();
        let size = self.settings.borrow().size;
        let Ok(mut d) = self.doc.try_borrow_mut() else { return };
        let Some(d) = d.as_mut() else { return };
        if d.heads.is_empty() {
            return;
        }
        let (v, h) = (adj.value(), adj.page_size());
        let p0 = self.page_at_y(d, (v - h).max(0.0));
        let p1 = self.page_at_y(d, v + 2.0 * h);
        for (id, f) in d.figs.iter_mut().enumerate() {
            if f.page >= p0 - 1 && f.page <= p1 + 1 {
                if f.state == FigState::Empty {
                    f.state = FigState::Requested;
                    let (top, bot, x0, x1) = f.block;
                    let scale = (size / f.body).clamp(0.6, 2.6);
                    let _ = d.fig_tx.send(FigReq { id, page: f.page, top, bot, x0, x1, scale, max_w, dev, glyphs: f.glyphs.clone() });
                }
            } else if (f.page < p0 - 6 || f.page > p1 + 6) && f.state == FigState::Loaded {
                f.pic.set_paintable(None::<&gdk::Paintable>);
                f.state = FigState::Empty;
            }
        }
    }

    fn set_figure(&self, id: usize, img: Option<FigImage>) {
        let dev = self.view.scale_factor().max(1) as f64;
        let Ok(mut d) = self.doc.try_borrow_mut() else { return };
        let Some(d) = d.as_mut() else { return };
        let Some(f) = d.figs.get_mut(id) else { return };
        match img {
            Some(img) => {
                let bytes = glib::Bytes::from_owned(img.data);
                let tex = gdk::MemoryTexture::new(img.w, img.h, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, img.stride);
                f.pic.set_size_request((img.w as f64 / dev).round() as i32, (img.h as f64 / dev).round() as i32);
                f.pic.set_paintable(Some(&tex));
                f.state = FigState::Loaded;
            }
            None => {
                f.pic.set_visible(false);
                f.state = FigState::Hidden;
            }
        }
    }

    /// The reading font as a Pango family list, with math fonts behind it for symbols.
    fn math_family(&self) -> String {
        math_family(self.settings.borrow().font)
    }

    fn formula_scale(&self, fv: &FormulaView, body: f64) -> f64 {
        self.fig_scale(body).min(self.content_width() / fv.w)
    }

    fn set_formula(&self, id: usize, f: Formula) {
        let width = self.content_width();
        let Ok(mut d) = self.doc.try_borrow_mut() else { return };
        let Some(d) = d.as_mut() else { return };
        let Some(slot) = d.figs.get_mut(id) else { return };
        if slot.formula.is_some() {
            slot.state = FigState::Formula;
            return;
        }
        let fv = Rc::new(FormulaView::new(f));
        let s = (self.settings.borrow().size / slot.body).clamp(0.6, 2.6).min(width / fv.w);
        fv.scale.set(s);
        let area = gtk::DrawingArea::new();
        area.set_content_width((fv.w * s).ceil() as i32);
        area.set_content_height((fv.h * s).ceil() as i32);
        let family = self.math_family();
        let view = fv.clone();
        area.set_draw_func(move |_, cr, _, _| draw_formula(cr, &view, &family));
        slot.pic.set_visible(false);
        slot.holder.append(&area);
        slot.formula = Some((area, fv));
        slot.state = FigState::Formula;
    }

    /// After a font or size change.
    fn refresh_formulas(&self) {
        let family = self.math_family();
        let Ok(d) = self.doc.try_borrow() else { return };
        let Some(d) = d.as_ref() else { return };
        for slot in &d.figs {
            if let Some((area, fv)) = &slot.formula {
                let s = self.formula_scale(fv, slot.body);
                fv.scale.set(s);
                area.set_content_width((fv.w * s).ceil() as i32);
                area.set_content_height((fv.h * s).ceil() as i32);
                let (view, family) = (fv.clone(), family.clone());
                area.set_draw_func(move |_, cr, _, _| draw_formula(cr, &view, &family));
            }
        }
    }

    /// Scroll to a page, or to the heading `title` on it when it has been read.
    fn go_to(self: &Rc<Self>, page: i32, title: Option<&str>) {
        let d = self.doc.borrow();
        let Some(d) = d.as_ref() else { return };
        let Some(head) = d.heads.get((page - 1).max(0) as usize) else { return };
        let mut target = self.buf.iter_at_mark(head);
        if let Some(t) = title {
            let limit = d.heads.get(page as usize).map_or(self.buf.end_iter(), |m| self.buf.iter_at_mark(m));
            let flags = gtk::TextSearchFlags::CASE_INSENSITIVE | gtk::TextSearchFlags::TEXT_ONLY;
            if let Some((s, _)) = target.forward_search(t.trim(), flags, Some(&limit)) {
                target = s;
            }
        }
        self.hold_at(&target, 0.0);
    }

    /// Keep `target` at `delta` pixels above the top of the view for a moment. Lines that haven't
    /// been laid out yet only have estimated heights, figures grow when they load and pages are
    /// inserted above, so a single scroll drifts; this re-aims until things settle or the reader
    /// scrolls.
    fn hold_at(self: &Rc<Self>, target: &gtk::TextIter, delta: f64) {
        match self.buf.mark("jump") {
            Some(m) => self.buf.move_mark(&m, target),
            // Right gravity: text inserted exactly here (an empty page filling in) goes before it.
            None => {
                self.buf.create_mark(Some("jump"), target, false);
            }
        }
        self.hold.set(Some((delta, 15)));
        self.aim();
        if self.hold_timer.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(w) = w.upgrade() else { return glib::ControlFlow::Break };
            match w.hold.get() {
                Some((delta, left)) if left > 0 => {
                    w.hold.set(Some((delta, left - 1)));
                    w.aim();
                    glib::ControlFlow::Continue
                }
                _ => {
                    w.hold.set(None);
                    w.hold_timer.set(false);
                    glib::ControlFlow::Break
                }
            }
        });
    }

    fn aim(&self) {
        let (Some((delta, _)), Some(m)) = (self.hold.get(), self.buf.mark("jump")) else { return };
        let adj = self.scroller.vadjustment();
        let y = self.view.iter_location(&self.buf.iter_at_mark(&m)).y() as f64 + delta;
        let v = y.min(adj.upper() - adj.page_size()).max(0.0);
        if (adj.value() - v).abs() > 1.0 {
            adj.set_value(v);
        }
    }

    /// The reader scrolled: stop holding the position.
    fn release(&self) {
        self.hold.set(None);
    }
}

/// Draws a formula's characters where the PDF has them, in the reading font (math fonts for
/// symbols), and its rules.
pub fn draw_formula(cr: &gtk::cairo::Context, fv: &FormulaView, family: &str) {
    let s = fv.scale.get();
    cr.set_source_rgb(205.0 / 255.0, 214.0 / 255.0, 244.0 / 255.0);
    for r in &fv.f.rules {
        let (x, y) = ((r[0] - fv.x0) * s, (fv.top - r[3]) * s);
        cr.rectangle(x, y, (r[2] - r[0]) * s, ((r[3] - r[1]) * s).max(1.0));
    }
    let _ = cr.fill();
    let layout = pangocairo::functions::create_layout(cr);
    for g in &fv.f.glyphs {
        let c = pdf::unpua(g.c);
        let mut desc = gtk::pango::FontDescription::new();
        desc.set_family(family);
        desc.set_absolute_size(g.size * s * gtk::pango::SCALE as f64);
        if g.italic && c.is_alphabetic() {
            desc.set_style(gtk::pango::Style::Italic);
        }
        if g.bold {
            desc.set_weight(gtk::pango::Weight::Bold);
        }
        layout.set_font_description(Some(&desc));
        let text: String = std::iter::once(c).chain(g.marks.chars()).collect();
        layout.set_text(&text);
        let (ink, logical) = layout.pixel_extents();
        let baseline = layout.baseline() as f64 / gtk::pango::SCALE as f64;
        let x = (g.x - fv.x0) * s;
        cr.save().ok();
        match g.stretch {
            // Big delimiters / operators: fit the glyph's ink over the measured span.
            Some((top, bot)) if ink.height() > 0 => {
                let (want_h, want_y) = ((top - bot) * s, (fv.top - top) * s);
                let sy = want_h / ink.height() as f64;
                let sx = if ink.width() > 0 { (g.w * s / ink.width() as f64).min(sy).max(0.6) } else { 1.0 };
                cr.translate(x - ink.x() as f64 * sx, want_y - ink.y() as f64 * sy);
                cr.scale(sx, sy);
            }
            _ => {
                // Our font's letters may be wider than the PDF's: squeeze to the PDF's advance.
                let adv = g.w * s;
                let sx = if logical.width() as f64 > adv * 1.08 && adv > 0.5 { adv / logical.width() as f64 } else { 1.0 };
                let y = match g.ink {
                    // Letters and digits sit on their baseline (already measured); anything else
                    // is centred on where its ink is in the PDF.
                    Some((top, bot)) if (!c.is_alphanumeric() || "gjpqyβγζημξρφχψ".contains(c)) && ink.height() > 0 => {
                        let want = (fv.top - (top + bot) / 2.0) * s;
                        want - (ink.y() as f64 + ink.height() as f64 / 2.0)
                    }
                    _ => (fv.top - g.y) * s - baseline,
                };
                cr.translate(x, y);
                cr.scale(sx, 1.0);
            }
        }
        pangocairo::functions::show_layout(cr, &layout);
        cr.restore().ok();
    }
}

/// A reading font as a Pango family list, with math fonts behind it for symbols.
pub fn math_family(font: usize) -> String {
    let css = FONTS[font.min(FONTS.len() - 1)].1;
    let fams: Vec<String> = css
        .split(',')
        .map(|f| f.trim().trim_matches('"').to_string())
        .map(|f| match f.as_str() { "sans-serif" => "Sans".into(), "serif" => "Serif".into(), _ => f })
        .collect();
    format!("{}, Noto Sans Math, DejaVu Math TeX Gyre, DejaVu Sans", fams.join(", "))
}
