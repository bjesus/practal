use adw::{prelude::*, subclass::prelude::*};
use gtk::{glib, glib::clone};

use super::reaction::MessageReaction;
use crate::{
    session::{MemberList, ReactionGroup, ReactionList},
    utils::BoundObjectWeakRef,
};

mod imp {
    use std::cell::RefCell;

    use glib::subclass::InitializingObject;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(
        resource = "/org/gnome/Fractal/ui/session_view/room_history/message_row/reaction_list.ui"
    )]
    pub struct MessageReactionList {
        #[template_child]
        wrap_box: TemplateChild<adw::WrapBox>,
        reaction_list: BoundObjectWeakRef<ReactionList>,
        children: RefCell<Vec<MessageReaction>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageReactionList {
        const NAME: &'static str = "ContentMessageReactionList";
        type Type = super::MessageReactionList;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);

            klass.set_css_name("message-reactions");
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageReactionList {
        fn dispose(&self) {
            self.reaction_list.disconnect_signals();
        }
    }

    impl WidgetImpl for MessageReactionList {}
    impl BinImpl for MessageReactionList {}

    impl MessageReactionList {
        /// Set the list of reactions.
        pub(super) fn set_reaction_list(&self, members: &MemberList, reaction_list: &ReactionList) {
            self.reaction_list.disconnect_signals();
            self.wrap_box.remove_all();
            self.children.borrow_mut().clear();

            let handler = reaction_list.connect_items_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                #[weak]
                members,
                move |list, pos, removed, added| {
                    imp.items_changed(list, &members, pos, removed, added);
                }
            ));
            self.reaction_list.set(reaction_list, vec![handler]);

            let n_items = reaction_list.n_items();
            if n_items > 0 {
                self.items_changed(reaction_list, members, 0, 0, n_items);
            }
        }

        /// Synchronize the `AdwWrapBox` children with `ReactionList` changes.
        fn items_changed(
            &self,
            list: &ReactionList,
            members: &MemberList,
            pos: u32,
            removed: u32,
            added: u32,
        ) {
            let mut children = self.children.borrow_mut();
            let pos = pos as usize;

            for child in children.drain(pos..pos + removed as usize) {
                self.wrap_box.remove(&child);
            }

            let mut new_children = Vec::with_capacity(added as usize);
            for idx in pos..pos + added as usize {
                let Some(group) = list.item(idx as u32).and_downcast::<ReactionGroup>() else {
                    break;
                };
                let reaction = MessageReaction::new(members.clone(), group);
                let prev_sibling = new_children
                    .last()
                    .or_else(|| pos.checked_sub(1).and_then(|p| children.get(p)));
                self.wrap_box.insert_child_after(
                    &reaction,
                    prev_sibling.map(Cast::upcast_ref::<gtk::Widget>),
                );
                new_children.push(reaction);
            }

            children.splice(pos..pos, new_children);
        }
    }
}

glib::wrapper! {
    /// A widget displaying the reactions of a message.
    pub struct MessageReactionList(ObjectSubclass<imp::MessageReactionList>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageReactionList {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Set the list of reactions.
    pub(crate) fn set_reaction_list(&self, members: &MemberList, reaction_list: &ReactionList) {
        self.imp().set_reaction_list(members, reaction_list);
    }
}
