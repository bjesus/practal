use adw::{prelude::*, subclass::prelude::*};
use gettextrs::gettext;
use gtk::{gdk, glib, glib::clone};
use matrix_sdk_ui::timeline::TimelineEventItemId;
use ruma::OwnedEventId;
use tracing::error;

use crate::{
    session::User,
    utils::{key_bindings, matrix::ext_traits::TimelineEventItemIdExt},
};

mod imp {
    use std::cell::{Cell, RefCell};

    use glib::subclass::InitializingObject;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate, glib::Properties)]
    #[template(resource = "/org/gnome/Fractal/ui/session_view/room_history/message_row/reply.ui")]
    #[properties(wrapper_type = super::MessageReply)]
    pub struct MessageReply {
        #[template_child]
        quote: TemplateChild<gtk::Grid>,
        #[template_child]
        related_content_sender: TemplateChild<gtk::Label>,
        #[template_child]
        related_content: TemplateChild<adw::Bin>,
        #[template_child]
        content: TemplateChild<adw::Bin>,
        /// Whether to show the header of the related content.
        #[property(get, set = Self::set_show_related_content_header, explicit_notify)]
        show_related_content_header: Cell<bool>,
        related_display_name_binding: RefCell<Option<glib::Binding>>,
        /// The ID of the event this message replies to.
        replied_to_event_id: RefCell<Option<OwnedEventId>>,
        /// The position where the pointer was pressed on the quote.
        press_position: Cell<(f64, f64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageReply {
        const NAME: &'static str = "ContentMessageReply";
        type Type = super::MessageReply;
        type ParentType = gtk::Grid;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);

            klass.install_action("message-reply.activate", None, |obj, _, _| {
                obj.imp().activate();
            });
            key_bindings::add_activate_bindings(klass, "message-reply.activate");
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for MessageReply {
        fn constructed(&self) {
            self.parent_constructed();

            let click = gtk::GestureClick::builder()
                .button(gdk::BUTTON_PRIMARY)
                .propagation_phase(gtk::PropagationPhase::Capture)
                .build();
            click.connect_pressed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |gesture, _, x, y| {
                    if imp.replied_to_event_id.borrow().is_none() {
                        return;
                    }

                    imp.press_position.set((x, y));
                    // Claim the sequence so selectable labels inside the quote don't
                    // consume the click and place a text cursor instead.
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            ));
            click.connect_released(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_, n_press, x, y| {
                    // Do not activate when the user is selecting text or double-clicking.
                    if n_press > 1 {
                        return;
                    }

                    let (press_x, press_y) = imp.press_position.get();
                    if (x - press_x).hypot(y - press_y) > 6.0 {
                        return;
                    }

                    imp.activate();
                }
            ));

            let quote: &gtk::Grid = self.quote.as_ref();
            quote.add_controller(click);
        }

        fn dispose(&self) {
            if let Some(binding) = self.related_display_name_binding.take() {
                binding.unbind();
            }
        }
    }

    impl WidgetImpl for MessageReply {}
    impl GridImpl for MessageReply {}

    impl MessageReply {
        /// Set whether to show the header of the related content.
        fn set_show_related_content_header(&self, show: bool) {
            if self.show_related_content_header.get() == show {
                return;
            }

            self.show_related_content_header.set(show);
            self.obj().notify_show_related_content_header();
        }

        /// Set the ID of the event this message replies to.
        pub(super) fn set_replied_to_event_id(&self, event_id: Option<OwnedEventId>) {
            let activatable = event_id.is_some();
            self.replied_to_event_id.replace(event_id);

            let quote: &gtk::Grid = self.quote.as_ref();
            self.obj()
                .action_set_enabled("message-reply.activate", activatable);
            quote.set_can_focus(activatable);

            if activatable {
                quote.add_css_class("activatable");
                quote.set_tooltip_text(Some(&gettext("Scroll to Replied Message")));
            } else {
                quote.remove_css_class("activatable");
                quote.set_tooltip_text(None);
            }
        }

        /// Scroll to and highlight the event this message replies to.
        fn activate(&self) {
            let Some(event_id) = self.replied_to_event_id.borrow().clone() else {
                return;
            };

            let identifier = TimelineEventItemId::EventId(event_id);
            if self
                .obj()
                .activate_action(
                    "room-history.scroll-to-event",
                    Some(&identifier.to_variant()),
                )
                .is_err()
            {
                error!("Could not activate `room-history.scroll-to-event` action");
            }
        }

        /// Set the sender of the replied-to event.
        pub(super) fn set_related_content_sender(&self, user: &User) {
            if let Some(binding) = self.related_display_name_binding.take() {
                binding.unbind();
            }

            let related_display_name_binding = user
                .bind_property("disambiguated-name", &*self.related_content_sender, "label")
                .sync_create()
                .build();
            self.related_display_name_binding
                .replace(Some(related_display_name_binding));
        }

        /// The widget containing the replied-to content.
        pub(super) fn related_content(&self) -> &adw::Bin {
            self.related_content.as_ref()
        }

        /// The widget containing the reply's content.
        pub(super) fn content(&self) -> &adw::Bin {
            self.content.as_ref()
        }
    }
}

glib::wrapper! {
    /// A widget displaying a reply to a message.
    pub struct MessageReply(ObjectSubclass<imp::MessageReply>)
        @extends gtk::Widget, gtk::Grid,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl MessageReply {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Set the sender of the replied-to event.
    pub(crate) fn set_related_content_sender(&self, user: &User) {
        self.imp().set_related_content_sender(user);
    }

    /// Set the ID of the event this message replies to.
    pub(crate) fn set_replied_to_event_id(&self, event_id: Option<OwnedEventId>) {
        self.imp().set_replied_to_event_id(event_id);
    }

    /// The widget containing the replied-to content.
    pub(crate) fn related_content(&self) -> &adw::Bin {
        self.imp().related_content()
    }

    /// The widget containing the reply's content.
    pub(crate) fn content(&self) -> &adw::Bin {
        self.imp().content()
    }
}
