use std::sync::OnceLock;

use adw::{prelude::*, subclass::prelude::*};
use gettextrs::gettext;
use gtk::{gdk, glib, glib::clone};
use serde::Deserialize;
use tracing::warn;

use crate::{
    components::AnimatedImagePaintable,
    spawn, spawn_tokio,
    utils::{
        CountedRef,
        media::{FrameDimensions, image::ImageDecoderSource},
    },
};

const KLIPY_BASE_URL: &str = "https://api.klipy.com/api/v1";
const MAX_SEND_GIF_BYTES: u64 = 8 * 1024 * 1024;
const TILE_COLUMN_WIDTH: i32 = 180;

fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

#[derive(Debug, Deserialize)]
struct KlipyResponse {
    data: KlipyData,
}

#[derive(Debug, Deserialize)]
struct KlipyData {
    data: Vec<KlipyGif>,
}

#[derive(Debug, Clone, Deserialize)]
struct KlipyGif {
    slug: String,
    #[serde(default)]
    title: String,
    file: KlipyFileSizes,
}

#[derive(Debug, Clone, Deserialize)]
struct KlipyFileSizes {
    hd: Option<KlipyFormats>,
    md: Option<KlipyFormats>,
    sm: Option<KlipyFormats>,
    xs: Option<KlipyFormats>,
}

#[derive(Debug, Clone, Deserialize)]
struct KlipyFormats {
    gif: Option<KlipyAsset>,
    webp: Option<KlipyAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct KlipyAsset {
    url: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    size: u64,
}

impl KlipyGif {
    fn preview_asset(&self) -> Option<&KlipyAsset> {
        self.file
            .sm
            .as_ref()
            .and_then(|f| f.webp.as_ref().or(f.gif.as_ref()))
            .or_else(|| {
                self.file
                    .xs
                    .as_ref()
                    .and_then(|f| f.webp.as_ref().or(f.gif.as_ref()))
            })
            .or_else(|| {
                self.file
                    .md
                    .as_ref()
                    .and_then(|f| f.webp.as_ref().or(f.gif.as_ref()))
            })
    }

    fn send_asset(&self, kind: KlipyKind) -> Option<(&str, &'static str)> {
        let pick_gif = || {
            let hd = self.file.hd.as_ref().and_then(|f| f.gif.as_ref());
            let md = self.file.md.as_ref().and_then(|f| f.gif.as_ref());
            let sm = self.file.sm.as_ref().and_then(|f| f.gif.as_ref());

            hd.filter(|a| a.size == 0 || a.size <= MAX_SEND_GIF_BYTES)
                .or(md)
                .or(hd)
                .or(sm)
                .map(|a| (a.url.as_str(), "gif"))
        };

        if kind == KlipyKind::Stickers {
            let hd = self.file.hd.as_ref().and_then(|f| f.webp.as_ref());
            let md = self.file.md.as_ref().and_then(|f| f.webp.as_ref());
            let sm = self.file.sm.as_ref().and_then(|f| f.webp.as_ref());

            if let Some(asset) = hd
                .filter(|a| a.size == 0 || a.size <= MAX_SEND_GIF_BYTES)
                .or(md)
                .or(hd)
                .or(sm)
            {
                return Some((asset.url.as_str(), "webp"));
            }
        }

        pick_gif()
    }

    fn filename(&self, ext: &str) -> String {
        let slug = self.slug.trim();
        if slug.is_empty() {
            format!("reaction.{ext}")
        } else {
            format!("{slug}.{ext}")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum KlipyKind {
    #[default]
    Gifs,
    Stickers,
}

impl KlipyKind {
    fn endpoint(self) -> &'static str {
        match self {
            Self::Gifs => "gifs",
            Self::Stickers => "stickers",
        }
    }

    fn search_placeholder(self) -> String {
        match self {
            Self::Gifs => gettext("Search Klipy GIFs…"),
            Self::Stickers => gettext("Search Klipy Stickers…"),
        }
    }
}

mod imp {
    use std::{
        cell::{Cell, RefCell},
        sync::LazyLock,
    };

    use glib::subclass::Signal;

    use super::*;

    #[derive(Debug, Default, glib::Properties)]
    #[properties(wrapper_type = super::GifPicker)]
    pub struct GifPicker {
        /// The Klipy API key used for trending and search requests.
        #[property(get, set = Self::set_api_key, explicit_notify)]
        api_key: RefCell<String>,
        stack: gtk::Stack,
        kind: Cell<KlipyKind>,
        search_entry: gtk::SearchEntry,
        results_stack: gtk::Stack,
        left_col: gtk::Box,
        right_col: gtk::Box,
        col_heights: Cell<(i32, i32)>,
        error_label: gtk::Label,
        request_id: Cell<u64>,
        debounce_source: RefCell<Option<glib::SourceId>>,
        loaded_for_key: RefCell<Option<String>>,
        pictures: RefCell<Vec<gtk::Picture>>,
        animation_refs: RefCell<Vec<CountedRef>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GifPicker {
        const NAME: &'static str = "ContentGifPicker";
        type Type = super::GifPicker;
        type ParentType = gtk::Popover;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("gif-picker");
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for GifPicker {
        fn signals() -> &'static [Signal] {
            static SIGNALS: LazyLock<Vec<Signal>> = LazyLock::new(|| {
                vec![
                    Signal::builder("gif-selected")
                        .param_types([
                            String::static_type(),
                            String::static_type(),
                            bool::static_type(),
                        ])
                        .build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_size_request(396, 420);

            // Missing API key page.
            let missing_key_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(12)
                .valign(gtk::Align::Center)
                .halign(gtk::Align::Center)
                .margin_start(20)
                .margin_end(20)
                .build();

            let title = gtk::Label::builder()
                .label(gettext("Klipy API Key Required"))
                .css_classes(["title-4"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build();
            let desc = gtk::Label::builder()
                .label(gettext(
                    "Add your free Klipy API key in Account Settings → Interface to search and send GIFs.",
                ))
                .css_classes(["dimmed"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build();
            let settings_btn = gtk::Button::builder()
                .label(gettext("Open Settings"))
                .halign(gtk::Align::Center)
                .css_classes(["pill", "suggested-action"])
                .build();
            settings_btn.connect_clicked(clone!(
                #[weak]
                obj,
                move |btn| {
                    obj.popdown();
                    let _ = btn.activate_action("session.open-account-settings", None);
                }
            ));
            missing_key_box.append(&title);
            missing_key_box.append(&desc);
            missing_key_box.append(&settings_btn);
            self.stack.add_named(&missing_key_box, Some("no-key"));

            // Main picker page.
            let main_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(4)
                .margin_end(4)
                .build();

            let gifs_btn = gtk::ToggleButton::builder()
                .label(gettext("GIFs"))
                .active(true)
                .hexpand(true)
                .build();
            let stickers_btn = gtk::ToggleButton::builder()
                .label(gettext("Stickers"))
                .group(&gifs_btn)
                .hexpand(true)
                .build();

            gifs_btn.connect_toggled(clone!(
                #[weak(rename_to = imp)]
                self,
                move |btn| {
                    if btn.is_active() {
                        imp.set_kind(KlipyKind::Gifs);
                    }
                }
            ));
            stickers_btn.connect_toggled(clone!(
                #[weak(rename_to = imp)]
                self,
                move |btn| {
                    if btn.is_active() {
                        imp.set_kind(KlipyKind::Stickers);
                    }
                }
            ));

            let mode_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .css_classes(["linked"])
                .build();
            mode_box.append(&gifs_btn);
            mode_box.append(&stickers_btn);
            main_box.append(&mode_box);

            self.search_entry
                .set_placeholder_text(Some(&KlipyKind::Gifs.search_placeholder()));
            self.search_entry.connect_search_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.schedule_search();
                }
            ));
            main_box.append(&self.search_entry);

            let spinner = adw::Spinner::new();
            self.results_stack.add_named(&spinner, Some("loading"));

            self.error_label.set_wrap(true);
            self.error_label.set_justify(gtk::Justification::Center);
            self.error_label.add_css_class("dimmed");
            self.error_label.set_margin_start(16);
            self.error_label.set_margin_end(16);
            self.results_stack
                .add_named(&self.error_label, Some("empty"));

            self.left_col.set_orientation(gtk::Orientation::Vertical);
            self.left_col.set_spacing(6);
            self.left_col.set_hexpand(true);
            self.left_col.set_valign(gtk::Align::Start);

            self.right_col.set_orientation(gtk::Orientation::Vertical);
            self.right_col.set_spacing(6);
            self.right_col.set_hexpand(true);
            self.right_col.set_valign(gtk::Align::Start);

            let mosaic_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .homogeneous(true)
                .valign(gtk::Align::Start)
                .build();
            mosaic_box.append(&self.left_col);
            mosaic_box.append(&self.right_col);

            let scrolled = gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&mosaic_box)
                .build();
            self.results_stack.add_named(&scrolled, Some("results"));
            self.results_stack.set_vexpand(true);

            main_box.append(&self.results_stack);
            self.stack.add_named(&main_box, Some("picker"));

            obj.set_child(Some(&self.stack));

            obj.connect_show(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.on_show();
                }
            ));
            obj.connect_hide(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.pause_animations();
                }
            ));
        }

        fn dispose(&self) {
            if let Some(source) = self.debounce_source.take() {
                source.remove();
            }
            self.animation_refs.borrow_mut().clear();
        }
    }

    impl WidgetImpl for GifPicker {}
    impl PopoverImpl for GifPicker {}

    impl GifPicker {
        fn set_api_key(&self, api_key: String) {
            let trimmed = api_key.trim().to_owned();
            if *self.api_key.borrow() == trimmed {
                return;
            }
            self.api_key.replace(trimmed);
            self.loaded_for_key.replace(None);
            self.obj().notify_api_key();

            if self.obj().is_visible() {
                self.on_show();
            }
        }

        fn on_show(&self) {
            let key = self.api_key.borrow().clone();
            if key.is_empty() {
                self.stack.set_visible_child_name("no-key");
                return;
            }

            self.stack.set_visible_child_name("picker");
            self.search_entry.grab_focus();
            self.resume_animations();

            if self.loaded_for_key.borrow().as_deref() != Some(key.as_str()) {
                self.loaded_for_key.replace(Some(key));
                self.fetch_gifs(self.search_entry.text().to_string());
            }
        }

        fn pause_animations(&self) {
            self.animation_refs.borrow_mut().clear();
        }

        fn resume_animations(&self) {
            let mut refs = self.animation_refs.borrow_mut();
            if !refs.is_empty() {
                return;
            }
            for picture in &*self.pictures.borrow() {
                if let Some(anim) = picture.paintable().and_downcast::<AnimatedImagePaintable>() {
                    refs.push(anim.animation_ref());
                }
            }
        }

        fn set_kind(&self, kind: KlipyKind) {
            if self.kind.get() == kind {
                return;
            }
            self.kind.set(kind);
            self.search_entry
                .set_placeholder_text(Some(&kind.search_placeholder()));
            if !self.api_key.borrow().is_empty() {
                self.fetch_gifs(self.search_entry.text().to_string());
            }
        }

        fn schedule_search(&self) {
            if let Some(source) = self.debounce_source.take() {
                source.remove();
            }

            let source = glib::timeout_add_local_once(
                std::time::Duration::from_millis(300),
                clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move || {
                        imp.debounce_source.replace(None);
                        let query = imp.search_entry.text().to_string();
                        imp.fetch_gifs(query);
                    }
                ),
            );
            self.debounce_source.replace(Some(source));
        }

        fn clear_results(&self) {
            self.pause_animations();
            self.pictures.borrow_mut().clear();
            self.col_heights.set((0, 0));

            while let Some(child) = self.left_col.first_child() {
                self.left_col.remove(&child);
            }
            while let Some(child) = self.right_col.first_child() {
                self.right_col.remove(&child);
            }
        }

        fn fetch_gifs(&self, query: String) {
            let api_key = self.api_key.borrow().clone();
            if api_key.is_empty() {
                self.stack.set_visible_child_name("no-key");
                return;
            }

            let req_id = self.request_id.get().wrapping_add(1);
            self.request_id.set(req_id);
            self.clear_results();
            self.results_stack.set_visible_child_name("loading");

            let endpoint = self.kind.get().endpoint();
            let trimmed = query.trim().to_owned();
            let url = if trimmed.is_empty() {
                format!("{KLIPY_BASE_URL}/{api_key}/{endpoint}/trending?per_page=24&page=1")
            } else {
                let encoded: String =
                    url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
                format!(
                    "{KLIPY_BASE_URL}/{api_key}/{endpoint}/search?q={encoded}&per_page=24&page=1"
                )
            };

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    let result = spawn_tokio!(async move {
                        let resp = http_client()
                            .get(&url)
                            .send()
                            .await
                            .map_err(|e| e.to_string())?;
                        let status = resp.status();
                        if !status.is_success() {
                            return Err(format!("Klipy API returned HTTP {status}"));
                        }
                        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
                        let parsed: KlipyResponse =
                            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                        Ok::<_, String>(parsed.data.data)
                    })
                    .await
                    .expect("task was not aborted");

                    if imp.request_id.get() != req_id {
                        return;
                    }

                    match result {
                        Ok(gifs) if gifs.is_empty() => {
                            imp.error_label.set_label(&gettext("No GIFs found"));
                            imp.results_stack.set_visible_child_name("empty");
                        }
                        Ok(gifs) => {
                            for gif in gifs {
                                imp.add_gif_tile(gif, req_id);
                            }
                            imp.results_stack.set_visible_child_name("results");
                        }
                        Err(err) => {
                            warn!("Could not load Klipy GIFs: {err}");
                            imp.error_label
                                .set_label(&gettext("Could not load GIFs. Check your API key."));
                            imp.results_stack.set_visible_child_name("empty");
                        }
                    }
                }
            ));
        }

        fn add_gif_tile(&self, gif: KlipyGif, req_id: u64) {
            let Some(preview) = gif.preview_asset().cloned() else {
                return;
            };
            let kind = self.kind.get();
            let Some((send_url, ext)) = gif.send_asset(kind) else {
                return;
            };
            let send_url = send_url.to_owned();
            let filename = gif.filename(ext);
            let is_sticker = kind == KlipyKind::Stickers;

            let tile_height = if preview.width > 0 && preview.height > 0 {
                ((TILE_COLUMN_WIDTH as f64 * preview.height as f64) / preview.width as f64)
                    .round()
                    .clamp(60.0, 260.0) as i32
            } else {
                120
            };

            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .can_shrink(true)
                .hexpand(true)
                .height_request(tile_height)
                .build();

            let button = gtk::Button::builder()
                .child(&picture)
                .hexpand(true)
                .halign(gtk::Align::Fill)
                .css_classes(["flat", "gif-tile"])
                .overflow(gtk::Overflow::Hidden)
                .build();

            if !gif.title.is_empty() {
                button.set_tooltip_text(Some(&gif.title));
            }

            let obj = self.obj();
            button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.popdown();
                    obj.emit_by_name::<()>("gif-selected", &[&send_url, &filename, &is_sticker]);
                }
            ));

            // Append to whichever column is currently shorter for a balanced mosaic.
            let (left_h, right_h) = self.col_heights.get();
            if left_h <= right_h {
                self.left_col.append(&button);
                self.col_heights.set((left_h + tile_height + 6, right_h));
            } else {
                self.right_col.append(&button);
                self.col_heights.set((left_h, right_h + tile_height + 6));
            }
            self.pictures.borrow_mut().push(picture.clone());

            let preview_url = preview.url;
            let preview_dims = FrameDimensions {
                width: TILE_COLUMN_WIDTH as u32,
                height: tile_height as u32,
            };

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                #[weak]
                picture,
                async move {
                    let bytes_res = spawn_tokio!(async move {
                        let resp = http_client().get(&preview_url).send().await?;
                        let bytes = resp.bytes().await?;
                        Ok::<_, reqwest::Error>(bytes.to_vec())
                    })
                    .await
                    .expect("task was not aborted");

                    if imp.request_id.get() != req_id {
                        return;
                    }

                    if let Ok(bytes) = bytes_res
                        && let Ok(source) = ImageDecoderSource::with_bytes(bytes).await
                        && let Ok(image) = source.decode_image(Some(preview_dims)).await
                    {
                        if imp.request_id.get() != req_id {
                            return;
                        }

                        let paintable = gdk::Paintable::from(image);
                        let iw = paintable.intrinsic_width();
                        let ih = paintable.intrinsic_height();
                        if iw > 0 && ih > 0 {
                            let allocated_w = picture.width().max(TILE_COLUMN_WIDTH);
                            let exact_h = ((allocated_w as f64 * ih as f64) / iw as f64)
                                .round()
                                .clamp(48.0, 280.0)
                                as i32;
                            picture.set_height_request(exact_h);
                        }
                        picture.set_paintable(Some(&paintable));

                        if imp.obj().is_visible()
                            && let Some(anim) = paintable.downcast_ref::<AnimatedImagePaintable>()
                        {
                            imp.animation_refs.borrow_mut().push(anim.animation_ref());
                        }
                    }
                }
            ));
        }
    }
}

glib::wrapper! {
    /// A popover to search and select GIFs from Klipy.
    pub struct GifPicker(ObjectSubclass<imp::GifPicker>)
        @extends gtk::Widget, gtk::Popover,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::ShortcutManager;
}

impl GifPicker {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn connect_gif_selected<F: Fn(&Self, &str, &str, bool) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "gif-selected",
            true,
            glib::closure_local!(move |obj: Self,
                                       url: String,
                                       filename: String,
                                       is_sticker: bool| {
                f(&obj, &url, &filename, is_sticker);
            }),
        )
    }
}

impl Default for GifPicker {
    fn default() -> Self {
        Self::new()
    }
}

/// Download the raw bytes of a GIF from the given URL.
pub(crate) async fn download_gif_bytes(url: &str) -> Result<Vec<u8>, String> {
    let url = url.to_owned();
    spawn_tokio!(async move {
        let resp = http_client()
            .get(&url)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("Failed to download GIF: HTTP {status}"));
        }
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        Ok(bytes.to_vec())
    })
    .await
    .expect("task was not aborted")
}
