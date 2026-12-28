use adw::{prelude::*, subclass::prelude::*};
use gtk::{
    glib,
    glib::{clone, closure_local},
};

use crate::{
    session::{GlobalAccountData, ReactionList},
    utils::BoundObject,
};

/// The default quick reactions, used to fill slots that are not taken by
/// frequently used emojis.
const DEFAULT_QUICK_REACTIONS: &[&str] = &["👍️", "👎️", "😄", "🎉", "😕", "❤️", "🚀"];

/// The number of quick reactions to present.
///
/// The grid has 4 columns and 2 rows, and the last cell is used by the "More
/// reactions" button.
const MAX_QUICK_REACTIONS: usize = 7;

/// The number of columns in the quick reactions grid.
const GRID_COLUMNS: usize = 4;

mod imp {

    use std::{cell::RefCell, collections::HashMap, sync::LazyLock};

    use glib::subclass::{InitializingObject, Signal};

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate, glib::Properties)]
    #[template(
        resource = "/org/gnome/Fractal/ui/session_view/room_history/event_actions/quick_reaction_chooser.ui"
    )]
    #[properties(wrapper_type = super::QuickReactionChooser)]
    pub struct QuickReactionChooser {
        #[template_child]
        reaction_grid: TemplateChild<gtk::Grid>,
        /// The list of reactions of the event for which this chooser is
        /// presented.
        #[property(get, set = Self::set_reactions, explicit_notify, nullable)]
        reactions: BoundObject<ReactionList>,
        /// The global account data to get the frequently used emojis from.
        #[property(get, set = Self::set_global_account_data, explicit_notify, nullable)]
        global_account_data: BoundObject<GlobalAccountData>,
        /// The quick reaction buttons, in display order.
        reaction_buttons: RefCell<Vec<gtk::ToggleButton>>,
        /// The quick reaction keys currently displayed, in display order.
        quick_reactions: RefCell<Vec<String>>,
        reaction_bindings: RefCell<HashMap<String, glib::Binding>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QuickReactionChooser {
        const NAME: &'static str = "QuickReactionChooser";
        type Type = super::QuickReactionChooser;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);
            Self::bind_template_callbacks(klass);
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for QuickReactionChooser {
        fn signals() -> &'static [Signal] {
            static SIGNALS: LazyLock<Vec<Signal>> =
                LazyLock::new(|| vec![Signal::builder("more-reactions-activated").build()]);
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();

            // Construct the quick reaction buttons.
            let grid = &self.reaction_grid;
            let mut buttons = Vec::with_capacity(MAX_QUICK_REACTIONS);
            for i in 0..MAX_QUICK_REACTIONS {
                let button = gtk::ToggleButton::builder()
                    .action_name("event.toggle-reaction")
                    .css_classes(["flat", "circular"])
                    .build();
                button.connect_clicked(|button| {
                    button.activate_action("context-menu.close", None).unwrap();
                });
                let column = (i % GRID_COLUMNS) as i32;
                let row = (i / GRID_COLUMNS) as i32;
                grid.attach(&button, column, row, 1, 1);
                buttons.push(button);
            }
            self.reaction_buttons.replace(buttons);
            self.update_quick_reactions();
        }
    }

    impl WidgetImpl for QuickReactionChooser {}
    impl BinImpl for QuickReactionChooser {}

    #[gtk::template_callbacks]
    impl QuickReactionChooser {
        /// Set the list of reactions of the event for which this chooser is
        /// presented.
        fn set_reactions(&self, reactions: Option<ReactionList>) {
            let prev_reactions = self.reactions.obj();

            if prev_reactions == reactions {
                return;
            }

            self.reactions.disconnect_signals();
            for (_, binding) in self.reaction_bindings.borrow_mut().drain() {
                binding.unbind();
            }

            // Reset the state of the buttons.
            for button in self.reaction_buttons.borrow().iter() {
                button.set_active(false);
            }

            if let Some(reactions) = reactions {
                let signal_handler = reactions.connect_items_changed(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_, _, _, _| {
                        imp.update_reactions();
                    }
                ));
                self.reactions.set(reactions, vec![signal_handler]);
            }

            self.update_reactions();
        }

        /// Set the global account data to get the frequently used emojis from.
        fn set_global_account_data(&self, global_account_data: Option<GlobalAccountData>) {
            let prev_global_account_data = self.global_account_data.obj();

            if prev_global_account_data == global_account_data {
                return;
            }

            self.global_account_data.disconnect_signals();

            if let Some(global_account_data) = global_account_data {
                let handler = global_account_data.connect_recent_emojis_changed(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_quick_reactions();
                    }
                ));
                self.global_account_data
                    .set(global_account_data, vec![handler]);
            }

            self.obj().notify_global_account_data();
            self.update_quick_reactions();
        }

        /// Update the emojis displayed by the quick reactions.
        fn update_quick_reactions(&self) {
            let mut quick_reactions = Vec::with_capacity(MAX_QUICK_REACTIONS);

            if let Some(global_account_data) = self.global_account_data.obj() {
                for emoji in global_account_data.recent_emojis_sorted_by_total() {
                    if quick_reactions.len() == MAX_QUICK_REACTIONS {
                        break;
                    }
                    if !quick_reactions.contains(&emoji) {
                        quick_reactions.push(emoji);
                    }
                }
            }

            for emoji in DEFAULT_QUICK_REACTIONS {
                if quick_reactions.len() == MAX_QUICK_REACTIONS {
                    break;
                }
                let emoji = (*emoji).to_owned();
                if !quick_reactions.contains(&emoji) {
                    quick_reactions.push(emoji);
                }
            }

            if *self.quick_reactions.borrow() == quick_reactions {
                return;
            }

            // The keys changed, so existing bindings are no longer valid.
            for (_, binding) in self.reaction_bindings.borrow_mut().drain() {
                binding.unbind();
            }

            self.quick_reactions.replace(quick_reactions.clone());

            let buttons = self.reaction_buttons.borrow();
            for (button, emoji) in buttons.iter().zip(quick_reactions.iter()) {
                button.set_label(emoji);
                button.set_action_target_value(Some(&emoji.to_variant()));
                button.set_active(false);
            }
            drop(buttons);

            self.update_reactions();
        }

        /// Update the state of the quick reactions.
        fn update_reactions(&self) {
            let mut reaction_bindings = self.reaction_bindings.borrow_mut();
            let reactions = self.reactions.obj();
            let quick_reactions = self.quick_reactions.borrow();
            let buttons = self.reaction_buttons.borrow();

            for (button, emoji) in buttons.iter().zip(quick_reactions.iter()) {
                if let Some(reaction) = reactions
                    .as_ref()
                    .and_then(|reactions| reactions.reaction_group_by_key(emoji))
                {
                    if reaction_bindings.get(emoji).is_none() {
                        let binding = reaction
                            .bind_property("has-own-user", button, "active")
                            .sync_create()
                            .build();
                        reaction_bindings.insert(emoji.clone(), binding);
                    }
                } else if let Some(binding) = reaction_bindings.remove(emoji) {
                    button.set_active(false);
                    binding.unbind();
                }
            }
        }

        /// Handle when the "More reactions" button is activated.
        #[template_callback]
        fn more_reactions_activated(&self) {
            self.obj()
                .emit_by_name::<()>("more-reactions-activated", &[]);
        }
    }
}

glib::wrapper! {
    /// A widget displaying quick reactions and taking its state from a [`ReactionList`].
    pub struct QuickReactionChooser(ObjectSubclass<imp::QuickReactionChooser>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl QuickReactionChooser {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Connect to the signal emitted when the "More reactions" button is
    /// activated.
    pub fn connect_more_reactions_activated<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "more-reactions-activated",
            true,
            closure_local!(move |obj: Self| {
                f(&obj);
            }),
        )
    }
}

impl Default for QuickReactionChooser {
    fn default() -> Self {
        Self::new()
    }
}
