//! ACO PDF: a quiet document viewer.
//!
//! Pages are drawn by poppler as white sheets in one scrolling column. Zoom
//! freely or to the page width, jump to a page, search text (matches are
//! highlighted in the accent colour), open protected documents.

mod poppler;
mod thumbnails;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use poppler::{Document, OpenError};

const CSS: &str = "
.pdf-view { background: @view_bg_color; }
.pdf-page { background: white; box-shadow: 0 2px 10px alpha(black, 0.25); }
.pdf-pages row { padding: 8px; }
.pdf-pages .pdf-page { border: 1px solid alpha(@window_fg_color, 0.18); }
.pdf-pager entry { min-width: 3em; }
.pdf-pager .dim-label { margin: 0 4px; }
";
const GAP: i32 = 18;

/// Search matches per page: (x, y, width, height) in points.
type Match = (f64, f64, f64, f64);
type Matches = Vec<Vec<Match>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoomMode {
    Width,
    Page,
    Manual,
}
const ZOOMS: &[f64] = &[0.5, 0.67, 0.8, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

struct Viewer {
    window: glib::WeakRef<adw::ApplicationWindow>,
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
    zoom_mode: Cell<ZoomMode>,
    zoom_label: gtk::Label,
    fit_scheduled: Cell<bool>,
    zoom_revision: Cell<u64>,
    offsets: RefCell<Vec<f64>>,
    page_list: gtk::StringList,
    page_selection: gtk::SingleSelection,
    matches: RefCell<Matches>,
    match_positions: RefCell<Vec<(usize, usize)>>,
    match_cursor: Cell<usize>,
    search_result: gtk::Label,
    search_task: RefCell<Option<glib::SourceId>>,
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
        dialog.present(self.window.upgrade().as_ref());
    }

    fn show(self: &Rc<Self>, path: &Path, document: Document) {
        let document = Rc::new(document);
        let sizes: Vec<_> = (0..document.pages())
            .map(|i| document.page(i).map_or((1.0, 1.0), |page| page.size()))
            .collect();
        if sizes.is_empty() {
            aco_common::toast(&self.stack, "Das Dokument enthält keine Seiten.");
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let title = document.title().unwrap_or_else(|| name.clone());
        self.title.set_title(&title);
        self.title
            .set_subtitle(if title != name { &name } else { "" });
        if let Some(window) = self.window.upgrade() {
            window.set_title(Some(&name));
        }
        self.zoom_revision
            .set(self.zoom_revision.get().wrapping_add(1));
        self.page_count.set_label(&format!("/ {}", sizes.len()));
        self.page_entry.set_text("1");
        self.search.set_text("");
        self.clear_search();

        while let Some(child) = self.pages_box.first_child() {
            self.pages_box.remove(&child);
        }
        let mut areas = Vec::new();
        for index in 0..sizes.len() {
            let area = gtk::DrawingArea::builder()
                .halign(gtk::Align::Center)
                .css_classes(["pdf-page"])
                .build();
            let document = document.clone();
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
                let positions = viewer.match_positions.borrow();
                let current = positions.get(viewer.match_cursor.get()).copied();
                let matches = viewer.matches.borrow();
                for (number, &(x, y, w, h)) in matches.get(index).into_iter().flatten().enumerate()
                {
                    let opacity = if current == Some((index, number)) {
                        0.64
                    } else {
                        0.30
                    };
                    cr.set_source_rgba(
                        accent.red().into(),
                        accent.green().into(),
                        accent.blue().into(),
                        opacity,
                    );
                    cr.rectangle(x, y, w, h);
                    let _ = cr.fill();
                }
            });
            self.pages_box.append(&area);
            areas.push(area);
        }
        let names: Vec<_> = (1..=sizes.len())
            .map(|page| format!("Seite {page}"))
            .collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        self.document.replace(Some(document));
        self.sizes.replace(sizes);
        self.areas.replace(areas);
        self.page_list.splice(0, self.page_list.n_items(), &names);
        self.stack.set_visible_child_name("document");
        self.scroller.vadjustment().set_value(0.0);
        self.scroller.hadjustment().set_value(0.0);
        self.apply_zoom();
        self.page_selection.set_selected(0);
        self.schedule_fit();
    }

    fn apply_zoom(&self) {
        let zoom = self.zoom.get();
        let mut top = f64::from(GAP);
        let mut offsets = Vec::new();
        for (area, (w, h)) in self.areas.borrow().iter().zip(self.sizes.borrow().iter()) {
            let height = (h * zoom).max(1.0) as i32;
            offsets.push(top);
            top += f64::from(height) + f64::from(GAP);
            area.set_content_width((w * zoom).max(1.0) as i32);
            area.set_content_height(height);
            area.queue_draw();
        }
        self.offsets.replace(offsets);
        self.zoom_label.set_label(&format!("{:.0} %", zoom * 100.0));
    }

    fn set_zoom_mode(self: &Rc<Self>, mode: ZoomMode) {
        self.zoom_mode.set(mode);
        self.schedule_fit();
    }

    fn schedule_fit(self: &Rc<Self>) {
        if self.zoom_mode.get() == ZoomMode::Manual
            || self.sizes.borrow().is_empty()
            || self.fit_scheduled.replace(true)
        {
            return;
        }
        let viewer = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(viewer) = viewer.upgrade() {
                viewer.fit_scheduled.set(false);
                viewer.fit_to_view();
            }
        });
    }

    fn fit_to_view(self: &Rc<Self>) {
        let width = self.scroller.hadjustment().page_size() - f64::from(2 * GAP);
        let height = self.scroller.vadjustment().page_size() - f64::from(2 * GAP);
        if width <= 0.0 || height <= 0.0 || self.zoom_mode.get() == ZoomMode::Manual {
            return;
        }
        let sizes = self.sizes.borrow();
        let widest = sizes.iter().map(|s| s.0).fold(1.0, f64::max);
        let tallest = sizes.iter().map(|s| s.1).fold(1.0, f64::max);
        drop(sizes);
        let zoom = match self.zoom_mode.get() {
            ZoomMode::Width => width / widest,
            ZoomMode::Page => (width / widest).min(height / tallest),
            ZoomMode::Manual => return,
        };
        self.set_zoom(zoom.clamp(0.05, 4.0));
    }

    fn set_zoom(self: &Rc<Self>, zoom: f64) {
        if (self.zoom.get() - zoom).abs() < 0.001 {
            return;
        }
        let adjustment = self.scroller.vadjustment();
        let offset = adjustment.value();
        let page = self.page_at(offset + f64::from(GAP));
        let page_top = self.page_offset(page).unwrap_or(offset);
        let relative = (offset - page_top) / self.zoom.get();
        self.zoom.set(zoom);
        self.apply_zoom();
        let revision = self.zoom_revision.get().wrapping_add(1);
        self.zoom_revision.set(revision);
        // Restore the reading position after GTK lays out the resized pages.
        let viewer = Rc::downgrade(self);
        self.scroller.add_tick_callback(move |_, _| {
            let (viewer, adjustment) = (viewer.clone(), adjustment.clone());
            glib::idle_add_local_once(move || {
                if let Some(viewer) = viewer
                    .upgrade()
                    .filter(|v| v.zoom_revision.get() == revision)
                {
                    let y = viewer.page_offset(page).unwrap_or(0.0) + relative * zoom;
                    adjustment.set_value(y);
                }
            });
            glib::ControlFlow::Break
        });
    }

    fn zoom_by(self: &Rc<Self>, direction: i32) {
        let now = self.zoom.get();
        let next = if direction > 0 {
            ZOOMS.iter().copied().find(|z| *z > now + 0.01)
        } else {
            ZOOMS.iter().rev().copied().find(|z| *z < now - 0.01)
        };
        if let Some(zoom) = next {
            self.zoom_mode.set(ZoomMode::Manual);
            self.set_zoom(zoom);
        }
    }

    fn page_offset(&self, index: usize) -> Option<f64> {
        self.offsets.borrow().get(index).copied()
    }

    fn page_at(&self, y: f64) -> usize {
        self.offsets
            .borrow()
            .partition_point(|&top| top <= y)
            .saturating_sub(1)
    }

    fn go_to(&self, index: usize) {
        let Some(last) = self.offsets.borrow().len().checked_sub(1) else {
            return;
        };
        let index = index.min(last);
        if let Some(top) = self.page_offset(index) {
            self.scroller.vadjustment().set_value(top - f64::from(GAP));
            self.update_page(index);
        }
    }

    fn update_page(&self, index: usize) {
        if !self.page_entry.has_focus() {
            self.page_entry.set_text(&(index + 1).to_string());
        }
        self.page_selection.set_selected(index as u32);
    }

    fn clear_search(&self) {
        if let Some(task) = self.search_task.take() {
            task.remove();
        }
        self.matches.borrow_mut().clear();
        self.match_positions.borrow_mut().clear();
        self.search_result.set_label("");
        self.redraw_matches();
    }

    fn redraw_matches(&self) {
        for area in self.areas.borrow().iter() {
            area.queue_draw();
        }
    }

    fn find(self: &Rc<Self>) {
        let text = self.search.text();
        let Some(document) = self.document.borrow().clone() else {
            return;
        };
        if text.trim().is_empty() {
            self.clear_search();
            return;
        }
        self.search_result.set_label("Suche …");
        let mut scanned = 0;
        let mut matches = Vec::new();
        let viewer = Rc::downgrade(self);
        // Let scrolling and input run between batches, including cancellation.
        let task = glib::idle_add_local(move || {
            let Some(viewer) = viewer.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let end = (scanned + 4).min(document.pages());
            matches.extend((scanned..end).map(|index| {
                document
                    .page(index)
                    .map(|page| page.find(&text))
                    .unwrap_or_default()
            }));
            scanned = end;
            if end < document.pages() {
                return glib::ControlFlow::Continue;
            }
            viewer.search_task.take();
            viewer.show_matches(std::mem::take(&mut matches));
            glib::ControlFlow::Break
        });
        self.search_task.replace(Some(task));
    }

    fn show_matches(self: &Rc<Self>, matches: Matches) {
        let positions: Vec<_> = matches
            .iter()
            .enumerate()
            .flat_map(|(page, matches)| (0..matches.len()).map(move |number| (page, number)))
            .collect();
        self.matches.replace(matches);
        let empty = positions.is_empty();
        self.match_positions.replace(positions);
        self.match_cursor.set(0);
        if empty {
            self.search_result.set_label("Keine Treffer");
            self.redraw_matches();
        } else {
            self.next_match(0);
        }
    }

    fn next_match(self: &Rc<Self>, step: isize) {
        let positions = self.match_positions.borrow();
        if positions.is_empty() {
            drop(positions);
            if !self.search_result.text().is_empty() {
                return;
            }
            self.find();
            return;
        }
        let cursor =
            (self.match_cursor.get() as isize + step).rem_euclid(positions.len() as isize) as usize;
        let (page, number) = positions[cursor];
        self.match_cursor.set(cursor);
        self.search_result
            .set_label(&format!("{} / {}", cursor + 1, positions.len()));
        if let (Some(top), Some(&(_, y, _, _))) = (
            self.page_offset(page),
            self.matches.borrow().get(page).and_then(|m| m.get(number)),
        ) {
            let adjustment = self.scroller.vadjustment();
            adjustment.set_value(top + y * self.zoom.get() - adjustment.page_size() / 3.0);
            self.update_page(page);
        }
        self.redraw_matches();
    }
}

fn build(app: &adw::Application) -> (adw::ApplicationWindow, Rc<Viewer>) {
    let title = adw::WindowTitle::new("PDF", "");
    let header = adw::HeaderBar::builder()
        .title_widget(&title)
        .css_classes(["aco-titlebar"])
        .build();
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
    let prev_page = aco_common::icon_button("go-previous-symbolic", "Vorherige Seite");
    let next_page = aco_common::icon_button("go-next-symbolic", "Nächste Seite");
    let pager = gtk::Box::builder()
        .spacing(4)
        .css_classes(["pdf-pager"])
        .build();
    pager.append(&prev_page);
    pager.append(&page_entry);
    pager.append(&page_count);
    pager.append(&next_page);
    let zoom_out = aco_common::icon_button("zoom-out-symbolic", "Verkleinern (Strg + −)");
    let zoom_modes = gio::Menu::new();
    zoom_modes.append(Some("Seitenbreite"), Some("win.fit"));
    zoom_modes.append(Some("Ganze Seite"), Some("win.fit-page"));
    zoom_modes.append(Some("Originalgröße"), Some("win.actual-size"));
    let fit = gtk::MenuButton::builder()
        .icon_name("zoom-fit-best-symbolic")
        .tooltip_text("Seitengröße")
        .menu_model(&zoom_modes)
        .build();
    let zoom_in = aco_common::icon_button("zoom-in-symbolic", "Vergrößern (Strg + +)");
    let find_toggle = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Suchen (Strg + F)")
        .build();
    let sidebar_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Seitenübersicht (F9)")
        .build();
    header.pack_start(&sidebar_toggle);
    header.pack_start(&open);
    header.pack_end(&find_toggle);

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Im Dokument suchen")
        .width_chars(16)
        .hexpand(true)
        .build();
    let previous = aco_common::icon_button("go-up-symbolic", "Vorheriger Treffer (Umschalt + F3)");
    let next = aco_common::icon_button("go-down-symbolic", "Nächster Treffer (F3)");
    let search_result = gtk::Label::builder()
        .css_classes(["dim-label", "numeric"])
        .build();
    let search_box = gtk::Box::builder().spacing(6).build();
    search_box.append(&search);
    search_box.append(&search_result);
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
        .margin_start(GAP)
        .margin_end(GAP)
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
    stack.set_vexpand(true);
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scroller, Some("document"));

    let page_list = gtk::StringList::new(&[]);
    let page_selection = gtk::SingleSelection::new(Some(page_list.clone()));
    let pages = gtk::ListView::builder()
        .model(&page_selection)
        .single_click_activate(true)
        .css_classes(["aco-navigation", "pdf-pages"])
        .build();
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 0);
    rail.add_css_class("aco-rail");
    rail.append(
        &gtk::Label::builder()
            .label("Seiten")
            .xalign(0.0)
            .css_classes(["aco-nav-heading"])
            .build(),
    );
    rail.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&pages)
            .vexpand(true)
            .build(),
    );
    let split = adw::OverlaySplitView::builder()
        .sidebar(&rail)
        .content(&stack)
        .show_sidebar(false)
        .min_sidebar_width(130.0)
        .max_sidebar_width(154.0)
        .build();
    split
        .bind_property("show-sidebar", &sidebar_toggle, "active")
        .bidirectional()
        .sync_create()
        .build();
    stack
        .bind_property("visible-child-name", &sidebar_toggle, "sensitive")
        .transform_to(|_, name: Option<String>| Some(name.as_deref() == Some("document")))
        .sync_create()
        .build();

    let zoom_label = gtk::Label::builder()
        .label("100 %")
        .css_classes(["numeric"])
        .build();
    let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    zoom.append(&zoom_out);
    zoom.append(&zoom_label);
    zoom.append(&zoom_in);
    zoom.append(&fit);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tools.add_css_class("aco-commandbar");
    let space = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    space.set_hexpand(true);
    tools.append(&pager);
    tools.append(&space);
    tools.append(&zoom);
    stack
        .bind_property("visible-child-name", &tools, "visible")
        .transform_to(|_, name: Option<String>| Some(name.as_deref() == Some("document")))
        .sync_create()
        .build();
    stack.connect_visible_child_name_notify({
        let split = split.downgrade();
        move |stack| {
            if let Some(split) = split.upgrade() {
                split.set_show_sidebar(
                    !split.is_collapsed()
                        && stack.visible_child_name().as_deref() == Some("document"),
                );
            }
        }
    });

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&tools);
    view.add_top_bar(&search_bar);
    view.set_content(Some(&aco_common::toast_overlay(&split)));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("PDF")
        .default_width(980)
        .default_height(820)
        .width_request(360)
        .height_request(360)
        .css_classes(["aco-workspace"])
        .content(&view)
        .build();
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        640.0,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    breakpoint.add_setter(&split, "show-sidebar", Some(&false.to_value()));
    window.add_breakpoint(breakpoint);

    let viewer = Rc::new(Viewer {
        window: window.downgrade(),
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
        zoom_mode: Cell::new(ZoomMode::Width),
        zoom_label,
        fit_scheduled: Cell::new(false),
        zoom_revision: Cell::default(),
        offsets: RefCell::default(),
        page_list,
        page_selection,
        matches: RefCell::default(),
        match_positions: RefCell::default(),
        match_cursor: Cell::new(0),
        search_result,
        search_task: RefCell::default(),
    });

    pages.set_factory(Some(&thumbnails::factory(&viewer)));
    pages.connect_activate({
        let viewer = Rc::downgrade(&viewer);
        move |_, index| {
            if let Some(viewer) = viewer.upgrade() {
                viewer.go_to(index as usize);
            }
        }
    });
    for (button, step) in [(&prev_page, -1), (&next_page, 1)] {
        button.connect_clicked({
            let viewer = Rc::downgrade(&viewer);
            move |_| {
                if let Some(viewer) = viewer.upgrade() {
                    let page = viewer.page_selection.selected() as usize;
                    viewer.go_to(page.saturating_add_signed(step));
                }
            }
        });
    }

    let open_dialog = Rc::new({
        let viewer = Rc::downgrade(&viewer);
        let app = app.clone();
        move || {
            let Some(window) = viewer.upgrade().and_then(|v| v.window.upgrade()) else {
                return;
            };
            let viewer = viewer.clone();
            let app = app.clone();
            aco_common::open_files(&window, "PDF öffnen", &["application/pdf"], move |files| {
                let mut paths = files.iter().filter_map(|f| f.path());
                if let (Some(path), Some(viewer)) = (paths.next(), viewer.upgrade()) {
                    viewer.open(&path, None);
                }
                for path in paths {
                    present(&app, Some(&path));
                }
            });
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
    page_entry.connect_activate({
        let v = Rc::downgrade(&viewer);
        move |entry| {
            let Some(v) = v.upgrade() else { return };
            if let Ok(n) = entry.text().trim().parse::<usize>() {
                v.go_to(n.saturating_sub(1));
            }
            entry.set_text(&(v.page_selection.selected() + 1).to_string());
            v.scroller.grab_focus();
        }
    });
    scroller.vadjustment().connect_value_changed({
        let v = Rc::downgrade(&viewer);
        move |adjustment| {
            if let Some(v) = v.upgrade() {
                let y = adjustment.value() + adjustment.page_size() / 3.0;
                v.update_page(v.page_at(y));
            }
        }
    });
    search.connect_activate({
        let v = Rc::downgrade(&viewer);
        move |_| {
            if let Some(v) = v.upgrade() {
                v.next_match(1);
            }
        }
    });
    search.connect_changed({
        let v = Rc::downgrade(&viewer);
        move |_| {
            if let Some(v) = v.upgrade() {
                v.clear_search();
            }
        }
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
        let v = Rc::downgrade(&viewer);
        move |c, _, dy| {
            if c.current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                if let Some(v) = v.upgrade() {
                    v.zoom_by(if dy < 0.0 { 1 } else { -1 });
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    scroller.add_controller(wheel);
    for adjustment in [scroller.hadjustment(), scroller.vadjustment()] {
        let v = Rc::downgrade(&viewer);
        adjustment.connect_page_size_notify(move |_| {
            if let Some(v) = v.upgrade() {
                v.schedule_fit();
            }
        });
    }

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
    window.connect_close_request({
        let v = Rc::downgrade(&viewer);
        move |_| {
            if let Some(v) = v.upgrade() {
                if let Some(task) = v.search_task.take() {
                    task.remove();
                }
            }
            glib::Propagation::Proceed
        }
    });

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
    for (action, keys, mode) in [
        ("fit", &["<Primary>0"][..], ZoomMode::Width),
        ("fit-page", &["<Primary>9"][..], ZoomMode::Page),
        ("actual-size", &["<Primary>1"][..], ZoomMode::Manual),
    ] {
        let v = viewer.clone();
        aco_common::action(app, &window, action, keys, move || {
            v.set_zoom_mode(mode);
            if mode == ZoomMode::Manual {
                v.set_zoom(1.0);
            }
        });
    }
    for (action, key, step) in [("next-match", "F3", 1), ("previous-match", "<Shift>F3", -1)] {
        let v = viewer.clone();
        aco_common::action(app, &window, action, &[key], move || v.next_match(step));
    }
    aco_common::action(app, &window, "pages", &["F9"], move || {
        if sidebar_toggle.is_sensitive() {
            sidebar_toggle.set_active(!sidebar_toggle.is_active());
        }
    });
    (window, viewer)
}

fn present(app: &adw::Application, path: Option<&Path>) {
    let (window, viewer) = build(app);
    if let Some(path) = path {
        viewer.open(path, None);
    }
    window.present();
}

fn main() -> glib::ExitCode {
    aco_common::run("org.aco.Pdf", false, |app, files| {
        aco_common::style(CSS);
        if files.is_empty() {
            present(app, None);
        }
        for path in files.iter().filter_map(|file| file.path()) {
            present(app, Some(&path));
        }
    })
}
