use adw::{prelude::*, subclass::prelude::*};
use gettextrs::gettext;
use gtk::{glib, glib::clone, pango};
use ruma::{
    OwnedEventId,
    events::{
        AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
        room::message::MessageType,
    },
};
use tracing::{error, warn};

use super::message_row::{ContentFormat, MessageText};
use crate::{
    components::Avatar, gettext_f, prelude::*, session::Room, spawn, spawn_tokio, toast,
    utils::matrix::MediaMessage,
};

mod imp {
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::PinnedMessagesDialog)]
    pub struct PinnedMessagesDialog {
        /// The room whose pinned messages are displayed.
        #[property(get, set, construct_only)]
        room: OnceCell<Room>,
        stack: OnceCell<gtk::Stack>,
        list_box: OnceCell<gtk::Box>,
        on_jump: OnceCell<Box<dyn Fn(OwnedEventId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PinnedMessagesDialog {
        const NAME: &'static str = "PinnedMessagesDialog";
        type Type = super::PinnedMessagesDialog;
        type ParentType = adw::Dialog;
    }

    #[glib::derived_properties]
    impl ObjectImpl for PinnedMessagesDialog {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_title(&gettext("Pinned Messages"));
            obj.set_content_width(480);
            obj.set_content_height(560);

            let toolbar_view = adw::ToolbarView::new();
            let header = adw::HeaderBar::new();
            toolbar_view.add_top_bar(&header);

            let stack = gtk::Stack::builder()
                .transition_type(gtk::StackTransitionType::Crossfade)
                .build();

            let loading_box = gtk::Box::builder()
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            loading_box.append(&adw::Spinner::new());
            stack.add_named(&loading_box, Some("loading"));

            let empty_page = adw::StatusPage::builder()
                .icon_name("view-pin-symbolic")
                .title(gettext("No Pinned Messages"))
                .description(gettext("Messages pinned in this room will appear here."))
                .build();
            stack.add_named(&empty_page, Some("empty"));

            let list_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(12)
                .margin_top(12)
                .margin_bottom(12)
                .margin_start(12)
                .margin_end(12)
                .build();

            let scrolled = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&list_box)
                .build();
            stack.add_named(&scrolled, Some("content"));
            stack.set_visible_child_name("loading");

            self.stack.set(stack.clone()).unwrap();
            self.list_box.set(list_box).unwrap();

            toolbar_view.set_content(Some(&stack));
            obj.set_child(Some(&toolbar_view));

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    imp.load_messages().await;
                }
            ));
        }
    }

    impl WidgetImpl for PinnedMessagesDialog {}
    impl AdwDialogImpl for PinnedMessagesDialog {}

    impl PinnedMessagesDialog {
        pub(super) fn set_on_jump(&self, callback: Box<dyn Fn(OwnedEventId)>) {
            let _ = self.on_jump.set(callback);
        }

        /// Fetch and display all pinned messages in the room (most recently
        /// pinned first).
        async fn load_messages(&self) {
            let room = self.room.get().unwrap().clone();
            room.load_pinned_events().await;

            let mut pinned_ids = room.pinned_event_ids();
            if pinned_ids.is_empty() {
                self.stack.get().unwrap().set_visible_child_name("empty");
                return;
            }

            // Show the most recently pinned messages first.
            pinned_ids.reverse();

            let matrix_room = room.matrix_room().clone();
            let ids_for_fetch = pinned_ids.clone();
            let handle = spawn_tokio!(async move {
                let mut fetched = Vec::with_capacity(ids_for_fetch.len());
                for event_id in ids_for_fetch {
                    let result = matrix_room.load_or_fetch_event(&event_id, None).await;
                    fetched.push((event_id, result));
                }
                fetched
            });

            let fetched = handle.await.expect("task was not aborted");
            let list_box = self.list_box.get().unwrap();
            let can_unpin = room.is_joined() && room.permissions().can_pin_events();
            let members = room.get_or_create_members();

            for (event_id, result) in fetched {
                let card = match result {
                    Ok(timeline_event) => match timeline_event.raw().deserialize() {
                        Ok(any_event) => {
                            self.build_event_card(&room, &members, &event_id, &any_event, can_unpin)
                        }
                        Err(error) => {
                            warn!("Could not deserialize pinned event {event_id}: {error}");
                            self.build_fallback_card(
                                &room,
                                &event_id,
                                &gettext("Could not display this pinned message."),
                                can_unpin,
                            )
                        }
                    },
                    Err(error) => {
                        warn!("Could not fetch pinned event {event_id}: {error}");
                        self.build_fallback_card(
                            &room,
                            &event_id,
                            &gettext("Could not load this pinned message."),
                            can_unpin,
                        )
                    }
                };
                list_box.append(&card);
            }

            self.stack.get().unwrap().set_visible_child_name("content");
        }

        /// Build a card widget for a deserialized pinned event.
        #[allow(clippy::too_many_lines)]
        fn build_event_card(
            &self,
            room: &Room,
            members: &crate::session::MemberList,
            event_id: &OwnedEventId,
            event: &AnySyncTimelineEvent,
            can_unpin: bool,
        ) -> gtk::Widget {
            let sender = members.get_or_create(event.sender().to_owned());
            let ts = event.origin_server_ts();

            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .css_classes(["card", "pinned-message-card"])
                .build();

            // Header: avatar + sender + timestamp + actions.
            let header = gtk::Box::builder()
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();

            let avatar = Avatar::new();
            avatar.set_size(28);
            avatar.set_data(Some(sender.avatar_data()));
            header.append(&avatar);

            let meta_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .hexpand(true)
                .build();

            let sender_label = gtk::Label::builder()
                .label(sender.disambiguated_name())
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(["heading"])
                .build();
            meta_box.append(&sender_label);

            let dt = glib::DateTime::from_unix_utc(i64::from(ts.as_secs()))
                .and_then(|dt| dt.to_local())
                .ok();
            if let Some(formatted_ts) = dt.and_then(|dt| dt.format("%x %X").ok()) {
                let ts_label = gtk::Label::builder()
                    .label(formatted_ts)
                    .xalign(0.0)
                    .css_classes(["dimmed", "caption"])
                    .build();
                meta_box.append(&ts_label);
            }
            header.append(&meta_box);

            self.append_card_actions(&header, &card, room, event_id, can_unpin);
            card.append(&header);

            // Body widget.
            let body_widget: gtk::Widget = match event {
                AnySyncTimelineEvent::MessageLike(msg_like) => match msg_like {
                    AnySyncMessageLikeEvent::RoomMessage(SyncMessageLikeEvent::Original(ev)) => {
                        match &ev.content.msgtype {
                            MessageType::Text(text) => {
                                let w = MessageText::new();
                                w.with_markup(
                                    text.formatted.clone(),
                                    text.body.clone(),
                                    room,
                                    ContentFormat::Natural,
                                    false,
                                );
                                w.upcast()
                            }
                            MessageType::Notice(notice) => {
                                let w = MessageText::new();
                                w.with_markup(
                                    notice.formatted.clone(),
                                    notice.body.clone(),
                                    room,
                                    ContentFormat::Natural,
                                    false,
                                );
                                w.upcast()
                            }
                            MessageType::Emote(emote) => {
                                let w = MessageText::new();
                                w.with_emote(
                                    emote.formatted.clone(),
                                    emote.body.clone(),
                                    &sender,
                                    room,
                                    ContentFormat::Natural,
                                    false,
                                );
                                w.upcast()
                            }
                            MessageType::Location(loc) => {
                                build_media_summary("map-marker-symbolic", &loc.body)
                            }
                            other => {
                                if let Some(media) = MediaMessage::from_message(other) {
                                    let (icon, fallback) = match &media {
                                        MediaMessage::Image(_) => {
                                            ("image-symbolic", gettext("Image"))
                                        }
                                        MediaMessage::Video(_) => {
                                            ("video-symbolic", gettext("Video"))
                                        }
                                        MediaMessage::Audio(_) => {
                                            ("audio-symbolic", gettext("Audio"))
                                        }
                                        MediaMessage::File(_) => {
                                            ("document-symbolic", gettext("File"))
                                        }
                                        MediaMessage::Sticker(_) => {
                                            ("emoji-symbolic", gettext("Sticker"))
                                        }
                                    };
                                    let text = media
                                        .caption()
                                        .map(|(c, _)| c.to_owned())
                                        .unwrap_or_else(|| {
                                            let body = other.body();
                                            if body.is_empty() {
                                                fallback
                                            } else {
                                                body.to_owned()
                                            }
                                        });
                                    build_media_summary(icon, &text)
                                } else {
                                    build_dimmed_label(&other.body())
                                }
                            }
                        }
                    }
                    AnySyncMessageLikeEvent::Sticker(SyncMessageLikeEvent::Original(ev)) => {
                        build_media_summary("emoji-symbolic", &ev.content.body)
                    }
                    AnySyncMessageLikeEvent::UnstablePollStart(SyncMessageLikeEvent::Original(
                        ev,
                    )) => build_media_summary(
                        "view-list-symbolic",
                        &gettext_f(
                            // Translators: Do NOT translate the content between '{' and '}',
                            // this is a variable name.
                            "Poll: {question}",
                            &[("question", &ev.content.poll_start().question.text)],
                        ),
                    ),
                    AnySyncMessageLikeEvent::RoomEncrypted(_) => {
                        build_dimmed_label(&gettext("Could not decrypt this message."))
                    }
                    _ => {
                        if msg_like.original_content().is_none() {
                            build_dimmed_label(&gettext("This message was removed."))
                        } else {
                            build_dimmed_label(&gettext("Unsupported message"))
                        }
                    }
                },
                _ => build_dimmed_label(&gettext("Unsupported event")),
            };

            let body_wrap = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .css_classes(["event-content"])
                .build();
            body_wrap.append(&body_widget);
            card.append(&body_wrap);

            card.upcast()
        }

        /// Build a fallback card when a pinned event could not be fetched or
        /// deserialized.
        fn build_fallback_card(
            &self,
            room: &Room,
            event_id: &OwnedEventId,
            message: &str,
            can_unpin: bool,
        ) -> gtk::Widget {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .css_classes(["card", "pinned-message-card"])
                .build();

            let row = gtk::Box::builder()
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            let label = build_dimmed_label(message);
            label.set_hexpand(true);
            row.append(&label);

            self.append_card_actions(&row, &card, room, event_id, can_unpin);
            card.append(&row);
            card.upcast()
        }

        /// Append Jump and (optional) Unpin buttons to a pinned message card.
        fn append_card_actions(
            &self,
            container: &gtk::Box,
            card: &gtk::Box,
            room: &Room,
            event_id: &OwnedEventId,
            can_unpin: bool,
        ) {
            let jump_btn = gtk::Button::builder()
                .icon_name("go-next-symbolic")
                .tooltip_text(gettext("Jump to Message"))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build();
            let jump_id = event_id.clone();
            jump_btn.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    if let Some(callback) = imp.on_jump.get() {
                        callback(jump_id.clone());
                    }
                    imp.obj().close();
                }
            ));
            container.append(&jump_btn);

            if can_unpin {
                let unpin_btn = gtk::Button::builder()
                    .icon_name("close-symbolic")
                    .tooltip_text(gettext("Unpin Message"))
                    .valign(gtk::Align::Center)
                    .css_classes(["flat", "circular"])
                    .build();
                let room = room.clone();
                let unpin_id = event_id.clone();
                unpin_btn.connect_clicked(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    #[weak]
                    card,
                    move |btn| {
                        btn.set_sensitive(false);
                        let room = room.clone();
                        let unpin_id = unpin_id.clone();
                        spawn!(clone!(
                            #[weak]
                            imp,
                            #[weak]
                            card,
                            #[weak]
                            btn,
                            async move {
                                match room.unpin_event(&unpin_id).await {
                                    Ok(_) => {
                                        let list_box = imp.list_box.get().unwrap();
                                        list_box.remove(&card);
                                        if list_box.first_child().is_none() {
                                            imp.stack
                                                .get()
                                                .unwrap()
                                                .set_visible_child_name("empty");
                                        }
                                    }
                                    Err(error) => {
                                        error!("Could not unpin message: {error}");
                                        btn.set_sensitive(true);
                                        toast!(imp.obj(), gettext("Could not unpin message"));
                                    }
                                }
                            }
                        ));
                    }
                ));
                container.append(&unpin_btn);
            }
        }
    }
}

glib::wrapper! {
    /// A dialog showing all pinned messages (`m.room.pinned_events`) in a room.
    pub struct PinnedMessagesDialog(ObjectSubclass<imp::PinnedMessagesDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl PinnedMessagesDialog {
    pub fn new<F: Fn(OwnedEventId) + 'static>(room: &Room, on_jump: F) -> Self {
        let obj: Self = glib::Object::builder().property("room", room).build();
        obj.imp().set_on_jump(Box::new(on_jump));
        obj
    }
}

fn build_media_summary(icon_name: &str, text: &str) -> gtk::Widget {
    let row = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let icon = gtk::Image::builder()
        .icon_name(icon_name)
        .css_classes(["dimmed"])
        .build();
    let label = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .xalign(0.0)
        .build();
    row.append(&icon);
    row.append(&label);
    row.upcast()
}

fn build_dimmed_label(text: &str) -> gtk::Widget {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .xalign(0.0)
        .css_classes(["dimmed"])
        .build()
        .upcast()
}
