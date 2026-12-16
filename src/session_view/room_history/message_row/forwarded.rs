use adw::subclass::prelude::*;
use gtk::glib;

mod imp {
    use glib::subclass::InitializingObject;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(
        resource = "/org/gnome/Fractal/ui/session_view/room_history/message_row/forwarded.ui"
    )]
    pub struct MessageForwarded {
        #[template_child]
        content: TemplateChild<adw::Bin>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageForwarded {
        const NAME: &'static str = "ContentMessageForwarded";
        type Type = super::MessageForwarded;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);
            klass.set_css_name("message-forwarded");
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageForwarded {}
    impl WidgetImpl for MessageForwarded {}
    impl BoxImpl for MessageForwarded {}

    impl MessageForwarded {
        /// The widget containing the forwarded content.
        pub(super) fn content(&self) -> &adw::Bin {
            self.content.as_ref()
        }
    }
}

glib::wrapper! {
    /// A widget displaying a message that was forwarded.
    pub struct MessageForwarded(ObjectSubclass<imp::MessageForwarded>)
        @extends gtk::Widget, gtk::Box,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl MessageForwarded {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// The widget containing the forwarded content.
    pub(crate) fn content(&self) -> &adw::Bin {
        self.imp().content()
    }
}

impl Default for MessageForwarded {
    fn default() -> Self {
        Self::new()
    }
}
