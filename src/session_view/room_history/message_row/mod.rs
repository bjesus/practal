use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, glib, glib::clone};
use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItemContent};
use ruma::events::room::message::MessageType;
use tracing::error;

mod audio;
mod caption;
mod content;
mod file;
mod forwarded;
mod info;
mod location;
mod media_group;
mod message_state_stack;
mod poll;
mod reaction;
mod reaction_list;
mod reply;
mod sender_name;
mod text;
mod visual_media;

pub(super) use self::text::MessageText;
pub use self::{
    content::{ContentFormat, MessageContent},
    media_group::MediaGroupRow,
};
use self::{
    message_state_stack::MessageStateStack, reaction_list::MessageReactionList,
    sender_name::MessageSenderName,
};
use super::{EventTimestamp, ReadReceiptsList};
use crate::{
    components::UserProfileDialog,
    prelude::*,
    session::{Event, EventHeaderState, Member, SessionSettings},
    utils::BoundObject,
};

mod imp {
    use std::{cell::RefCell, marker::PhantomData};

    use glib::subclass::InitializingObject;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate, glib::Properties)]
    #[template(resource = "/org/gnome/Fractal/ui/session_view/room_history/message_row/mod.ui")]
    #[properties(wrapper_type = super::MessageRow)]
    pub struct MessageRow {
        #[template_child]
        grid: TemplateChild<gtk::Grid>,
        #[template_child]
        avatar_button: TemplateChild<gtk::Button>,
        #[template_child]
        header: TemplateChild<gtk::Box>,
        #[template_child]
        display_name: TemplateChild<MessageSenderName>,
        #[template_child]
        timestamp: TemplateChild<EventTimestamp>,
        #[template_child]
        content: TemplateChild<MessageContent>,
        #[template_child]
        message_state: TemplateChild<MessageStateStack>,
        #[template_child]
        reactions: TemplateChild<MessageReactionList>,
        #[template_child]
        read_receipts: TemplateChild<ReadReceiptsList>,
        binding: RefCell<Option<glib::Binding>>,
        settings_handler: RefCell<Option<(glib::WeakRef<SessionSettings>, glib::SignalHandlerId)>>,
        /// The event that is presented.
        #[property(get, set = Self::set_event, explicit_notify)]
        event: BoundObject<Event>,
        /// The sender of the event that is presented.
        #[property(get = Self::sender)]
        sender: PhantomData<Option<Member>>,
        /// The texture of the image preview displayed by the descendant of this
        /// widget, if any.
        #[property(get = Self::texture)]
        texture: PhantomData<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageRow {
        const NAME: &'static str = "ContentMessageRow";
        type Type = super::MessageRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            EventTimestamp::ensure_type();
            ReadReceiptsList::ensure_type();

            Self::bind_template(klass);
            Self::bind_template_callbacks(klass);
            klass.set_css_name("message-row");
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for MessageRow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            self.content.connect_format_notify(clone!(
                #[weak(rename_to = imp)]
                self,
                move |content| {
                    imp.reactions.set_visible(!matches!(
                        content.format(),
                        ContentFormat::Compact | ContentFormat::Ellipsized
                    ));
                }
            ));
            self.content.connect_texture_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.notify_texture();
                }
            ));
        }

        fn dispose(&self) {
            if let Some(binding) = self.binding.take() {
                binding.unbind();
            }
            if let Some((settings_ref, handler)) = self.settings_handler.take()
                && let Some(settings) = settings_ref.upgrade()
            {
                settings.disconnect(handler);
            }
        }
    }

    impl WidgetImpl for MessageRow {}
    impl BinImpl for MessageRow {}

    #[gtk::template_callbacks]
    impl MessageRow {
        /// Set the event that is presented.
        fn set_event(&self, event: Event) {
            let obj = self.obj();

            // Remove signals and bindings from the previous event.
            self.event.disconnect_signals();
            if let Some(binding) = self.binding.take() {
                binding.unbind();
            }
            if let Some((settings_ref, handler)) = self.settings_handler.take()
                && let Some(settings) = settings_ref.upgrade()
            {
                settings.disconnect(handler);
            }

            let sender = event.sender();
            self.display_name.set_sender(Some(sender));

            let state_binding = event
                .bind_property("state", &*self.message_state, "state")
                .sync_create()
                .build();

            self.binding.replace(Some(state_binding));

            let header_state_handler = event.connect_header_state_notify(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.update_header();
                }
            ));

            // Listening to changes in the source might not be enough, there are
            // changes that we display that do not affect the source, like
            // related events.
            let item_changed_handler = event.connect_item_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.update_content();
                }
            ));

            if let Some(session) = event.room().session() {
                let settings = session.settings();
                let settings_handler = settings.connect_use_chat_bubbles_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_bubble_mode();
                    }
                ));
                self.settings_handler
                    .replace(Some((settings.downgrade(), settings_handler)));
            }

            self.reactions
                .set_reaction_list(&event.room().get_or_create_members(), &event.reactions());
            self.event
                .set(event, vec![header_state_handler, item_changed_handler]);

            obj.notify_event();
            obj.notify_sender();

            self.update_content();
            self.update_bubble_mode();
        }

        /// The sender of the event that is presented.
        fn sender(&self) -> Option<Member> {
            self.event.obj().map(|event| event.sender())
        }

        /// Update the header for the current event.
        fn update_header(&self) {
            let Some(event) = self.event.obj() else {
                return;
            };

            let header_state = event.header_state();
            let use_bubbles = event
                .room()
                .session()
                .is_some_and(|session| session.settings().use_chat_bubbles());
            let is_own = event.sender_id() == *event.room().own_member().user_id();
            let avatar_name_visible =
                header_state == EventHeaderState::Full && !(use_bubbles && is_own);
            let header_visible = header_state != EventHeaderState::Hidden;

            self.avatar_button.set_visible(avatar_name_visible);
            self.display_name.set_visible(avatar_name_visible);
            self.header.set_visible(header_visible);

            if let Some(row) = self.obj().parent() {
                if header_state == EventHeaderState::Full {
                    row.add_css_class("has-avatar");
                } else {
                    row.remove_css_class("has-avatar");
                }
            }
        }

        /// Update layout and CSS classes for chat bubble mode.
        fn update_bubble_mode(&self) {
            let Some(event) = self.event.obj() else {
                return;
            };
            let obj = self.obj();
            let use_bubbles = event
                .room()
                .session()
                .is_some_and(|session| session.settings().use_chat_bubbles());

            if use_bubbles {
                let is_own = event.sender_id() == *event.room().own_member().user_id();
                let align = if is_own {
                    gtk::Align::End
                } else {
                    gtk::Align::Start
                };

                obj.add_css_class("chat-bubble");
                if is_own {
                    obj.add_css_class("own");
                } else {
                    obj.remove_css_class("own");
                }
                self.content.add_css_class("bubble");
                self.update_bubble_content_classes(event);

                self.grid.set_halign(align);
                self.content.set_hexpand(false);
                self.content.set_halign(align);
                self.reactions.set_halign(align);
                self.read_receipts.set_halign(align);
                self.timestamp.set_halign(align);
            } else {
                obj.remove_css_class("chat-bubble");
                obj.remove_css_class("own");
                self.content.remove_css_class("bubble");
                self.content.remove_css_class("media-bubble");
                self.content.remove_css_class("sticker-bubble");

                self.grid.set_halign(gtk::Align::Fill);
                self.content.set_hexpand(true);
                self.content.set_halign(gtk::Align::Fill);
                self.reactions.set_halign(gtk::Align::Fill);
                self.read_receipts.set_halign(gtk::Align::Fill);
                self.timestamp.set_halign(gtk::Align::Fill);
            }

            self.update_header();
        }

        /// Update specialized bubble classes for media and sticker messages.
        fn update_bubble_content_classes(&self, event: Event) {
            let is_plain_content = event.reply_to_id().is_none() && !event.is_forwarded();
            let (is_sticker, is_media) = if is_plain_content {
                match event.content() {
                    TimelineItemContent::MsgLike(msg_like) => match msg_like.kind {
                        MsgLikeKind::Sticker(_) => (true, false),
                        MsgLikeKind::Message(msg) => (
                            false,
                            matches!(
                                msg.msgtype(),
                                MessageType::Image(_)
                                    | MessageType::Video(_)
                                    | MessageType::Location(_)
                            ),
                        ),
                        _ => (false, false),
                    },
                    _ => (false, false),
                }
            } else {
                (false, false)
            };

            if is_sticker {
                self.content.add_css_class("sticker-bubble");
            } else {
                self.content.remove_css_class("sticker-bubble");
            }

            if is_media {
                self.content.add_css_class("media-bubble");
            } else {
                self.content.remove_css_class("media-bubble");
            }
        }

        /// Update the content for the current event.
        fn update_content(&self) {
            let Some(event) = self.event.obj() else {
                return;
            };

            self.content.update_for_event(&event);
            if self.content.has_css_class("bubble") {
                self.update_bubble_content_classes(event);
            }
        }

        /// Get the texture displayed by this widget, if any.
        pub(super) fn texture(&self) -> Option<gdk::Texture> {
            self.content.texture()
        }

        /// View the profile of the sender.
        #[template_callback]
        fn view_sender_profile(&self) {
            let Some(sender) = self.sender() else {
                error!("Could not open profile for missing sender");
                return;
            };

            let dialog = UserProfileDialog::new();
            dialog.set_room_member(sender);
            dialog.present(Some(&*self.obj()));
        }
    }
}

glib::wrapper! {
    /// A row displaying a message in the timeline.
    pub struct MessageRow(ObjectSubclass<imp::MessageRow>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageRow {
    pub fn new() -> Self {
        glib::Object::new()
    }
}

impl Default for MessageRow {
    fn default() -> Self {
        Self::new()
    }
}
