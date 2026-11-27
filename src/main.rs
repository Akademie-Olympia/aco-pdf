//! ACO PDF: a quiet document viewer.
//!
//! Pages are drawn by poppler as white sheets in one scrolling column. Zoom
//! freely or to the page width, jump to a page, search text (matches are
//! highlighted in the accent colour), open protected documents.

mod poppler;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use poppler::{Document, OpenError};

const CSS: &str = "
.pdf-view { background: @view_bg_color; }
.pdf-page { background: white; box-shadow: 0 2px 10px alpha(black, 0.25); }
";
const GAP: i32 = 18;

/// Search matches per page: (x, y, width, height) in points.
type Matches = Vec<Vec<(f64, f64, f64, f64)>>;
const ZOOMS: &[f64] = &[0.5, 0.67, 0.8, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

struct Viewer {
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    stack: gtk::Stack,
    scroller: gtk::ScrolledWindow,
    pages_box: gtk::Box,
    page_entry: gtk::Entry,
    page_count: gtk::Label,
    search: gtk::SearchEntry,
    document: RefCell<Option<Rc<Document>>>,
    sizes: RefCell<Vec<(f64, f64)>>,
    areas: RefCell<Vec<gtk::DrawingArea>>,
    zoom: Cell<f64>,
    fit_width: Cell<bool>,
    matches: Rc<RefCell<Matches>>,
    match_pages: RefCell<Vec<usize>>,
    match_cursor: Cell<usize>,
    path: RefCell<Option<PathBuf>>,
}

impl Viewer {
    fn open(self: &Rc<Self>, path: &Path, password: Option<&str>) {
        match Document::open(path, password) {
            Ok(document) => self.show(path, document),
            Err(OpenError::Password) => self.ask_password(path, password.is_some()),
            Err(OpenError::Other(e)) => {
                aco_common::toast(&self.stack, &format!("Kann nicht geöffnet werden: {e}"))
            }
        }
    }

    fn ask_password(self: &Rc<Self>, path: &Path, wrong: bool) {
        let entry = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .activates_default(true)
            .build();
        let dialog = adw::AlertDialog::new(
            Some("Passwort erforderlich"),
            Some(if wrong {
                "Das Passwort war falsch."
            } else {
                "Dieses Dokument ist geschützt."
            }),
        );
        dialog.set_extra_child(Some(&entry));
        dialog.add_response("cancel", "Abbrechen");
        dialog.add_response("open", "Öffnen");
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("open"));
        let (viewer, path) = (self.clone(), path.to_owned());
        dialog.connect_response(Some("open"), move |_, _| {
            viewer.open(&path, Some(&entry.text()))
        });
        dialog.present(Some(&self.window));
    }

    fn show(self: &Rc<Self>, path: &Path, document: Document) {
        let document = Rc::new(document);
        let sizes: Vec<(f64, f64)> = (0..document.pages())
            .filter_map(|i| document.page(i).map(|p| p.size()))
            .collect();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.title
            .set_title(&document.title().unwrap_or_else(|| name.clone()));
        self.title.set_subtitle(&name);
        self.window.set_title(Some(&name));
        self.page_count.set_label(&format!("/ {}", sizes.len()));
        self.page_entry.set_text("1");
        *self.path.borrow_mut() = Some(path.to_owned());
        *self.matches.borrow_mut() = vec![Vec::new(); sizes.len()];

        while let Some(child) = self.pages_box.first_child() {
            self.pages_box.remove(&child);
        }
        let mut areas = Vec::new();
        for index in 0..sizes.len() {
            let area = gtk::DrawingArea::builder()
                .halign(gtk::Align::Center)
                .css_classes(["pdf-page"])
                .build();
            let (document, matches) = (document.clone(), self.matches.clone());
            let viewer = Rc::downgrade(self);
            area.set_draw_func(move |_, cr, _, _| {
                let Some(viewer) = viewer.upgrade() else {
                    return;
                };
                let zoom = viewer.zoom.get();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                let _ = cr.paint();
                cr.scale(zoom, zoom);
                if let Some(page) = document.page(index as i32) {
                    page.render(cr);
                }
                let accent = adw::StyleManager::default().accent_color_rgba();
                cr.set_source_rgba(
                    accent.red().into(),
                    accent.green().into(),
                    accent.blue().into(),
                    0.35,
                );
                for &(x, y, w, h) in matches.borrow().get(index).into_iter().flatten() {
                    cr.rectangle(x, y, w, h);
                }
                let _ = cr.fill();
            });
            self.pages_box.append(&area);
            areas.push(area);
        }
        *self.document.borrow_mut() = Some(document);
        *self.sizes.borrow_mut() = sizes;
        *self.areas.borrow_mut() = areas;
        self.stack.set_visible_child_name("document");
        // Fit the width once the window has its size.
        let viewer = self.clone();
        glib::idle_add_local_once(move || viewer.set_fit_width());
    }

    fn apply_zoom(&self) {
        let zoom = self.zoom.get();
        for (area, (w, h)) in self.areas.borrow().iter().zip(self.sizes.borrow().iter()) {
            area.set_content_width((w * zoom) as i32);
            area.set_content_height((h * zoom) as i32);
            area.queue_draw();
        }
    }

    fn set_fit_width(&self) {
        let widest = self.sizes.borrow().iter().map(|s| s.0).fold(1.0, f64::max);
        let available = f64::from(self.scroller.width() - 2 * GAP - 24).max(200.0);
        self.fit_width.set(true);
        self.zoom.set(available / widest);
        self.apply_zoom();
    }

    fn zoom_by(&self, direction: i32) {
        let now = self.zoom.get();
        let next = if direction > 0 {
            ZOOMS.iter().copied().find(|z| *z > now + 0.01)
        } else {
            ZOOMS.iter().rev().copied().find(|z| *z < now - 0.01)
        };
        if let Some(z) = next {
            self.fit_width.set(false);
            self.zoom.set(z);
            self.apply_zoom();
        }
    }

    /// Top of page `index` in the scrolled box.
    fn page_offset(&self, index: usize) -> f64 {
        let zoom = self.zoom.get();
        let above: f64 = self
            .sizes
            .borrow()
            .iter()
            .take(index)
            .map(|s| s.1 * zoom + f64::from(GAP))
            .sum();
        above + f64::from(GAP)
    }

    fn go_to(&self, index: usize) {
        let count = self.sizes.borrow().len();
        if count == 0 {
            return;
        }
        let index = index.min(count - 1);
        self.scroller
            .vadjustment()
            .set_value(self.page_offset(index) - f64::from(GAP) / 2.0);
    }

    /// The page at the top of the view, for the page counter.
    fn current_page(&self) -> usize {
        let y = self.scroller.vadjustment().value() + self.scroller.height() as f64 / 3.0;
        let count = self.sizes.borrow().len();
        (0..count)
            .rev()
            .find(|&i| self.page_offset(i) <= y)
            .unwrap_or(0)
    }

    fn find(&self) {
        let text = self.search.text().to_string();
        let Some(document) = self.document.borrow().clone() else {
            return;
        };
        let mut pages = Vec::new();
        let mut matches = Vec::new();
        for i in 0..document.pages() {
            let found = if text.is_empty() {
                Vec::new()
            } else {
                document.page(i).map(|p| p.find(&text)).unwrap_or_default()
            };
            if !found.is_empty() {
                pages.push(i as usize);
            }
            matches.push(found);
        }
        *self.matches.borrow_mut() = matches;
        for area in self.areas.borrow().iter() {
            area.queue_draw();
        }
        let count = pages.len();
        *self.match_pages.borrow_mut() = pages;
        self.match_cursor.set(0);
        if !text.is_empty() {
            if count == 0 {
                aco_common::toast(&self.stack, "Nicht gefunden");
            } else {
                self.next_match(0);
            }
        }
    }

    fn next_match(&self, step: isize) {
        let pages = self.match_pages.borrow();
        if pages.is_empty() {
            return;
        }
        let cursor =
            (self.match_cursor.get() as isize + step).rem_euclid(pages.len() as isize) as usize;
        self.match_cursor.set(cursor);
        self.go_to(pages[cursor]);
    }
}

fn build(app: &adw::Application) -> Rc<Viewer> {
    let title = adw::WindowTitle::new("PDF", "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let open = aco_common::icon_button("document-open-symbolic", "Öffnen (Strg + O)");
    let page_entry = gtk::Entry::builder()
        .width_chars(4)
        .max_width_chars(5)
        .xalign(1.0)
        .input_purpose(gtk::InputPurpose::Digits)
        .build();
    let page_count = gtk::Label::builder()
        .css_classes(["dim-label", "numeric"])
        .build();
    let pager = gtk::Box::builder().spacing(6).build();
    pager.append(&page_entry);
    pager.append(&page_count);
    let zoom_out = aco_common::icon_button("zoom-out-symbolic", "Verkleinern (Strg + −)");
    let fit = aco_common::icon_button("zoom-fit-best-symbolic", "Seitenbreite (Strg + 0)");
    let zoom_in = aco_common::icon_button("zoom-in-symbolic", "Vergrößern (Strg + +)");
    let find_toggle = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Suchen (Strg + F)")
        .build();
    header.pack_start(&open);
    header.pack_start(&pager);
    header.pack_end(&find_toggle);
    header.pack_end(&zoom_in);
    header.pack_end(&fit);
    header.pack_end(&zoom_out);

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Im Dokument suchen")
        .width_chars(30)
        .build();
    let previous = aco_common::icon_button("go-up-symbolic", "Vorheriger Treffer (Shift + Enter)");
    let next = aco_common::icon_button("go-down-symbolic", "Nächster Treffer (Enter)");
    let search_box = gtk::Box::builder().spacing(6).build();
    search_box.append(&search);
    search_box.append(&previous);
    search_box.append(&next);
    let search_bar = gtk::SearchBar::builder()
        .child(&search_box)
        .show_close_button(true)
        .build();
    search_bar.connect_entry(&search);
    find_toggle
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();

    let pages_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(GAP)
        .margin_top(GAP)
        .margin_bottom(GAP)
        .halign(gtk::Align::Center)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&pages_box)
        .vexpand(true)
        .css_classes(["pdf-view"])
        .build();
    let empty_open = gtk::Button::builder()
        .label("PDF öffnen …")
        .css_classes(["pill", "suggested-action"])
        .halign(gtk::Align::Center)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("x-office-document-symbolic")
        .title("PDF")
        .description("Ein Dokument hierher ziehen oder öffnen.")
        .child(&empty_open)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scroller, Some("document"));

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    content.append(&search_bar);
    content.append(&stack);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&aco_common::toast_overlay(&content)));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("PDF")
        .default_width(980)
        .default_height(820)
        .content(&view)
        .build();

    let viewer = Rc::new(Viewer {
        window: window.clone(),
        title,
        stack,
        scroller: scroller.clone(),
        pages_box,
        page_entry: page_entry.clone(),
        page_count,
        search: search.clone(),
        document: RefCell::default(),
        sizes: RefCell::default(),
        areas: RefCell::default(),
        zoom: Cell::new(1.0),
        fit_width: Cell::new(true),
        matches: Rc::default(),
        match_pages: RefCell::default(),
        match_cursor: Cell::new(0),
        path: RefCell::default(),
    });

    let open_dialog = Rc::new({
        let viewer = viewer.clone();
        move || {
            let v = viewer.clone();
            aco_common::open_files(
                &viewer.window,
                "PDF öffnen",
                &["application/pdf"],
                move |files| {
                    if let Some(path) = files.first().and_then(|f| f.path()) {
                        v.open(&path, None);
                    }
                },
            );
        }
    });
    for button in [&open, &empty_open] {
        let open_dialog = open_dialog.clone();
        button.connect_clicked(move |_| open_dialog());
    }
    zoom_in.connect_clicked({
        let v = viewer.clone();
        move |_| v.zoom_by(1)
    });
    zoom_out.connect_clicked({
        let v = viewer.clone();
        move |_| v.zoom_by(-1)
    });
    fit.connect_clicked({
        let v = viewer.clone();
        move |_| v.set_fit_width()
    });
    page_entry.connect_activate({
        let v = viewer.clone();
        move |entry| {
            if let Ok(n) = entry.text().trim().parse::<usize>() {
                v.go_to(n.saturating_sub(1));
            }
        }
    });
    scroller.vadjustment().connect_value_changed({
        let v = Rc::downgrade(&viewer);
        move |_| {
            if let Some(v) = v.upgrade() {
                if !v.page_entry.has_focus() {
                    v.page_entry.set_text(&(v.current_page() + 1).to_string());
                }
            }
        }
    });
    search.connect_activate({
        let v = viewer.clone();
        move |_| {
            if v.match_pages.borrow().is_empty() {
                v.find();
            } else {
                v.next_match(1);
            }
        }
    });
    search.connect_search_changed({
        let v = viewer.clone();
        move |_| v.match_pages.borrow_mut().clear()
    });
    next.connect_clicked({
        let v = viewer.clone();
        move |_| v.next_match(1)
    });
    previous.connect_clicked({
        let v = viewer.clone();
        move |_| v.next_match(-1)
    });

    // Ctrl + wheel zooms; a resized window keeps fitting the width.
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    wheel.connect_scroll({
        let v = viewer.clone();
        move |c, _, dy| {
            if c.current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                v.zoom_by(if dy < 0.0 { 1 } else { -1 });
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    scroller.add_controller(wheel);
    window.connect_default_width_notify({
        let v = viewer.clone();
        move |_| {
            if v.fit_width.get() && v.document.borrow().is_some() {
                let v = v.clone();
                glib::idle_add_local_once(move || v.set_fit_width());
            }
        }
    });

    let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    drop.connect_drop({
        let v = viewer.clone();
        move |_, value, _, _| {
            if let Some(path) = value.get::<gio::File>().ok().and_then(|f| f.path()) {
                v.open(&path, None);
                return true;
            }
            false
        }
    });
    window.add_controller(drop);

    aco_common::action(app, &window, "open", &["<Primary>o"], {
        let o = open_dialog.clone();
        move || o()
    });
    aco_common::action(app, &window, "find", &["<Primary>f"], {
        let t = find_toggle.clone();
        move || t.set_active(true)
    });
    aco_common::action(
        app,
        &window,
        "zoom-in",
        &["<Primary>plus", "<Primary>equal"],
        {
            let v = viewer.clone();
            move || v.zoom_by(1)
        },
    );
    aco_common::action(app, &window, "zoom-out", &["<Primary>minus"], {
        let v = viewer.clone();
        move || v.zoom_by(-1)
    });
    aco_common::action(app, &window, "fit", &["<Primary>0"], {
        let v = viewer.clone();
        move || v.set_fit_width()
    });
    viewer
}

fn main() -> glib::ExitCode {
    aco_common::run("org.aco.Pdf", false, |app, files| {
        aco_common::style(CSS);
        let viewer = build(app);
        if let Some(path) = files.first().and_then(|f| f.path()) {
            viewer.open(&path, None);
        }
        viewer.window.present();
    })
}
