//! Virtualized page thumbnails rendered on demand for visible rows.

use std::rc::Rc;

use adw::prelude::*;

use crate::Viewer;

const THUMBNAIL_SIZE: i32 = 56;

pub(crate) fn factory(viewer: &Rc<Viewer>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let thumbnail = gtk::DrawingArea::builder()
            .content_width(THUMBNAIL_SIZE)
            .content_height(THUMBNAIL_SIZE)
            .halign(gtk::Align::Center)
            .css_classes(["pdf-page"])
            .build();
        let label = gtk::Label::builder().css_classes(["caption"]).build();
        let row = gtk::Box::new(gtk::Orientation::Vertical, 5);
        row.append(&thumbnail);
        row.append(&label);
        item.set_child(Some(&row));
    });
    let viewer = Rc::downgrade(viewer);
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(row) = item.child() else { return };
        let Some(thumbnail) = row.first_child().and_downcast::<gtk::DrawingArea>() else {
            return;
        };
        let Some(label) = row.last_child().and_downcast::<gtk::Label>() else {
            return;
        };
        let Some(text) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        label.set_label(&text.string());
        let index = item.position();
        let Some(viewer) = viewer.upgrade() else {
            return;
        };
        let Some(document) = viewer.document.borrow().clone() else {
            return;
        };
        let size = viewer.sizes.borrow().get(index as usize).copied();
        if let Some((width, height)) = size {
            let scale = f64::from(THUMBNAIL_SIZE) / width.max(height).max(1.0);
            thumbnail.set_content_width((width * scale).max(1.0) as i32);
            thumbnail.set_content_height((height * scale).max(1.0) as i32);
            thumbnail.set_draw_func(move |_, cr, _, _| {
                cr.scale(scale, scale);
                if let Some(page) = document.page(index as i32) {
                    page.render(cr);
                }
            });
            thumbnail.queue_draw();
        }
    });
    factory
}
