use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, glib, graphene, gsk};

use super::AnimatedImagePaintable;

/// The minimum zoom level.
const MIN_ZOOM: f64 = 1.0;
/// The maximum zoom level.
const MAX_ZOOM: f64 = 10.0;
/// The scroll delta factor used to compute the zoom speed.
const SCROLL_ZOOM_SPEED: f64 = 0.15;

mod imp {
    use std::cell::{Cell, OnceCell};

    use super::*;

    #[derive(Debug, glib::Properties)]
    #[properties(wrapper_type = super::ZoomablePicture)]
    pub struct ZoomablePicture {
        /// The picture displaying the image.
        pub(super) picture: OnceCell<gtk::Picture>,
        /// The current zoom level.
        pub(super) zoom: Cell<f64>,
        /// The horizontal offset of the image from the center of the widget.
        pub(super) offset_x: Cell<f64>,
        /// The vertical offset of the image from the center of the widget.
        pub(super) offset_y: Cell<f64>,
        /// The offset when the current drag started.
        drag_start_offset: Cell<(f64, f64)>,
        /// The last known pointer position in widget coordinates.
        pointer_position: Cell<Option<(f64, f64)>>,
        /// The last scale delta reported by the pinch gesture.
        pinch_last_scale: Cell<f64>,
        /// The drag gesture used to pan the zoomed image.
        drag: OnceCell<gtk::GestureDrag>,
        /// Whether the image is currently zoomed in.
        #[property(get, explicit_notify)]
        zoomed: Cell<bool>,
    }

    impl Default for ZoomablePicture {
        fn default() -> Self {
            Self {
                picture: OnceCell::new(),
                zoom: Cell::new(MIN_ZOOM),
                offset_x: Cell::new(0.0),
                offset_y: Cell::new(0.0),
                drag_start_offset: Cell::new((0.0, 0.0)),
                pointer_position: Cell::new(None),
                pinch_last_scale: Cell::new(1.0),
                drag: OnceCell::new(),
                zoomed: Cell::new(false),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ZoomablePicture {
        const NAME: &'static str = "ZoomablePicture";
        type Type = super::ZoomablePicture;
        type ParentType = adw::Bin;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ZoomablePicture {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .hexpand(true)
                .vexpand(true)
                .build();
            obj.set_child(Some(&picture));
            self.picture
                .set(picture)
                .expect("picture should be uninitialized");

            // Pinch to zoom, with touch screens and touchpads.
            let zoom_gesture = gtk::GestureZoom::new();
            zoom_gesture.connect_begin(glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    obj.imp().pinch_last_scale.set(1.0);
                }
            ));
            zoom_gesture.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |gesture, scale| {
                    if !scale.is_finite() || scale <= 0.0 {
                        return;
                    }

                    let imp = obj.imp();
                    let last_scale = imp.pinch_last_scale.replace(scale);
                    if !last_scale.is_finite() || last_scale <= 0.0 {
                        return;
                    }

                    let focal = imp.pinch_focal_point(gesture);
                    obj.zoom_around(focal, scale / last_scale);
                }
            ));
            obj.add_controller(zoom_gesture);

            // Scroll to zoom.
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            scroll.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _, dy| {
                    if !dy.is_finite() || dy == 0.0 {
                        return glib::Propagation::Proceed;
                    }

                    let imp = obj.imp();
                    let focal = imp.pointer_position.get().unwrap_or_else(|| imp.center());
                    let factor = (-dy * SCROLL_ZOOM_SPEED).exp();
                    obj.zoom_around(focal, factor);

                    glib::Propagation::Stop
                }
            ));
            obj.add_controller(scroll);

            // Keep track of the pointer position to zoom around it.
            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| {
                    obj.imp().pointer_position.set(Some((x, y)));
                }
            ));
            obj.add_controller(motion);

            // Drag to pan when zoomed in. The gesture is only attached while
            // zoomed so it does not interfere with the viewer's swipe gesture.
            let drag = gtk::GestureDrag::builder().button(1).build();
            drag.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |_, _, _| {
                    let imp = obj.imp();
                    imp.drag_start_offset
                        .set((imp.offset_x.get(), imp.offset_y.get()));
                }
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                move |_, dx, dy| {
                    let imp = obj.imp();
                    let (start_x, start_y) = imp.drag_start_offset.get();
                    obj.set_offset(start_x + dx, start_y + dy);
                }
            ));
            self.drag.set(drag).expect("drag should be uninitialized");
        }
    }

    impl WidgetImpl for ZoomablePicture {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let zoom = self.zoom.get();
            let offset_x = self.offset_x.get();
            let offset_y = self.offset_y.get();
            let width = f64::from(obj.width());
            let height = f64::from(obj.height());

            // Use mipmapped trilinear filtering when downscaling raster textures
            // so high-resolution photos render crisply without aliasing.
            if let Some(paintable) = self.picture.get().and_then(|p| p.paintable())
                && let Some(texture) =
                    paintable
                        .downcast_ref::<gdk::Texture>()
                        .cloned()
                        .or_else(|| {
                            paintable
                                .downcast_ref::<AnimatedImagePaintable>()
                                .and_then(AnimatedImagePaintable::current_texture)
                        })
                && width > 0.0
                && height > 0.0
            {
                let (base_w, base_h) = self.base_image_size(width, height);
                let draw_w = base_w * zoom;
                let draw_h = base_h * zoom;
                let draw_x = (width - draw_w) / 2.0 + offset_x;
                let draw_y = (height - draw_h) / 2.0 + offset_y;

                let is_downscaling =
                    f64::from(texture.width()) > draw_w || f64::from(texture.height()) > draw_h;
                let filter = if is_downscaling {
                    gsk::ScalingFilter::Trilinear
                } else {
                    gsk::ScalingFilter::Linear
                };

                snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
                snapshot.append_scaled_texture(
                    &texture,
                    filter,
                    &graphene::Rect::new(
                        draw_x as f32,
                        draw_y as f32,
                        draw_w as f32,
                        draw_h as f32,
                    ),
                );
                snapshot.pop();
                return;
            }

            if (zoom - MIN_ZOOM).abs() < f64::EPSILON
                && offset_x.abs() < f64::EPSILON
                && offset_y.abs() < f64::EPSILON
            {
                self.parent_snapshot(snapshot);
                return;
            }

            let width = width as f32;
            let height = height as f32;
            let center_x = width / 2.0 + offset_x as f32;
            let center_y = height / 2.0 + offset_y as f32;

            snapshot.save();
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width, height));
            snapshot.translate(&graphene::Point::new(center_x, center_y));
            snapshot.scale(zoom as f32, zoom as f32);
            snapshot.translate(&graphene::Point::new(-width / 2.0, -height / 2.0));
            self.parent_snapshot(snapshot);
            snapshot.pop();
            snapshot.restore();
        }
    }

    impl BinImpl for ZoomablePicture {}

    impl ZoomablePicture {
        /// The center of the widget.
        pub(super) fn center(&self) -> (f64, f64) {
            let obj = self.obj();
            (f64::from(obj.width()) / 2.0, f64::from(obj.height()) / 2.0)
        }

        /// The focal point of a pinch gesture.
        fn pinch_focal_point(&self, gesture: &gtk::GestureZoom) -> (f64, f64) {
            // Touchpad gestures have a zero-sized bounding box, so use the
            // pointer position in that case.
            if let Some(bbox) = gesture.bounding_box()
                && (bbox.width() > 0 || bbox.height() > 0)
            {
                return (
                    f64::from(bbox.x()) + f64::from(bbox.width()) / 2.0,
                    f64::from(bbox.y()) + f64::from(bbox.height()) / 2.0,
                );
            }

            self.pointer_position.get().unwrap_or_else(|| self.center())
        }

        /// The size of the image when it is fitted inside the widget.
        fn base_image_size(&self, width: f64, height: f64) -> (f64, f64) {
            let Some(paintable) = self.picture.get().and_then(|picture| picture.paintable()) else {
                return (width, height);
            };

            let image_width = f64::from(paintable.intrinsic_width());
            let image_height = f64::from(paintable.intrinsic_height());
            if image_width <= 0.0 || image_height <= 0.0 || width <= 0.0 || height <= 0.0 {
                return (width, height);
            }

            let scale = (width / image_width).min(height / image_height);
            (image_width * scale, image_height * scale)
        }

        /// Clamp the offset so the image stays within the widget bounds.
        pub(super) fn clamp_offset(&self) {
            let zoom = self.zoom.get();
            let width = f64::from(self.obj().width());
            let height = f64::from(self.obj().height());
            let (base_width, base_height) = self.base_image_size(width, height);

            let max_x = ((base_width * zoom - width) / 2.0).max(0.0);
            let max_y = ((base_height * zoom - height) / 2.0).max(0.0);

            self.offset_x.set(self.offset_x.get().clamp(-max_x, max_x));
            self.offset_y.set(self.offset_y.get().clamp(-max_y, max_y));
        }

        /// Update whether the image is zoomed in.
        pub(super) fn update_zoomed(&self) {
            let zoomed = self.zoom.get() > MIN_ZOOM + f64::EPSILON;
            if self.zoomed.get() == zoomed {
                return;
            }

            self.zoomed.set(zoomed);
            let obj = self.obj();
            let drag = self.drag.get().expect("drag should be initialized");
            if zoomed {
                if drag.widget().is_none() {
                    obj.add_controller(drag.clone());
                }
            } else if drag.widget().is_some() {
                obj.remove_controller(drag);
            }

            obj.notify_zoomed();
        }
    }
}

glib::wrapper! {
    /// A picture that can be zoomed with scroll or pinch gestures and panned
    /// when zoomed in.
    pub struct ZoomablePicture(ObjectSubclass<imp::ZoomablePicture>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ZoomablePicture {
    pub(super) fn new() -> Self {
        glib::Object::new()
    }

    /// Set the paintable to display.
    pub(super) fn set_paintable(&self, paintable: &impl IsA<gdk::Paintable>) {
        let picture = self
            .imp()
            .picture
            .get()
            .expect("picture should be initialized");
        picture.set_paintable(Some(paintable));
    }

    /// Get the displayed paintable, if any.
    pub(super) fn paintable(&self) -> Option<gdk::Paintable> {
        self.imp()
            .picture
            .get()
            .and_then(|picture| picture.paintable())
    }

    /// Reset the zoom and offset to their initial values.
    pub(super) fn reset_zoom(&self) {
        let imp = self.imp();
        imp.zoom.set(MIN_ZOOM);
        imp.offset_x.set(0.0);
        imp.offset_y.set(0.0);
        imp.update_zoomed();
        self.queue_draw();
    }

    /// Zoom around the given focal point by the given factor.
    fn zoom_around(&self, focal: (f64, f64), factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }

        let imp = self.imp();
        let old_zoom = imp.zoom.get();
        let new_zoom = (old_zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (new_zoom - old_zoom).abs() < f64::EPSILON {
            return;
        }

        let width = f64::from(self.width());
        let height = f64::from(self.height());
        let old_center_x = width / 2.0 + imp.offset_x.get();
        let old_center_y = height / 2.0 + imp.offset_y.get();
        let ratio = new_zoom / old_zoom;
        let new_center_x = focal.0 + ratio * (old_center_x - focal.0);
        let new_center_y = focal.1 + ratio * (old_center_y - focal.1);

        imp.zoom.set(new_zoom);
        imp.offset_x.set(new_center_x - width / 2.0);
        imp.offset_y.set(new_center_y - height / 2.0);
        imp.clamp_offset();
        imp.update_zoomed();
        self.queue_draw();
    }

    /// Set the offset of the image from the center of the widget.
    fn set_offset(&self, x: f64, y: f64) {
        let imp = self.imp();
        imp.offset_x.set(x);
        imp.offset_y.set(y);
        imp.clamp_offset();
        self.queue_draw();
    }
}
