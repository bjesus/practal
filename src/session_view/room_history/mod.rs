use std::{collections::HashSet, sync::LazyLock, time::Duration};

use adw::{prelude::*, subclass::prelude::*};
use gettextrs::gettext;
use gtk::{gdk, gio, glib, glib::clone, graphene};
use matrix_sdk::ruma::EventId;
use matrix_sdk_ui::timeline::TimelineEventItemId;
use ruma::{
    OwnedEventId,
    api::client::receipt::create_receipt::v3::ReceiptType,
    events::room::{message::MessageType, power_levels::PowerLevelAction},
};
use tracing::{error, warn};

mod call_row;
mod divider_row;
mod event_actions;
mod event_row;
mod event_timestamp;
mod member_timestamp;
mod message_row;
mod message_toolbar;
mod pinned_messages_dialog;
mod read_receipts_list;
mod state;
mod title;
mod typing_row;
mod verification_info_bar;

use self::{
    call_row::CallRow,
    divider_row::DividerRow,
    event_actions::*,
    event_row::EventRow,
    event_timestamp::EventTimestamp,
    message_row::{MediaGroupRow, MessageRow},
    message_toolbar::MessageToolbar,
    pinned_messages_dialog::PinnedMessagesDialog,
    read_receipts_list::ReadReceiptsList,
    state::{StateGroupRow, StateRow},
    title::RoomHistoryTitle,
    typing_row::TypingRow,
    verification_info_bar::VerificationInfoBar,
};
use super::{RoomDetails, room_details};
use crate::{
    Window,
    components::{DragOverlay, confirm_leave_room_dialog},
    ngettext_f,
    prelude::*,
    session::{
        Event, MemberList, Membership, MembershipListKind, ReceiptPosition, Room,
        TargetRoomCategory, Timeline, VirtualItem, VirtualItemKind,
    },
    spawn, toast,
    utils::{BoundObject, GroupingListGroup, GroupingListModel, LoadingState, TemplateCallbacks},
};

/// The time to wait before considering that scrolling has ended.
const SCROLL_TIMEOUT: Duration = Duration::from_millis(500);
/// The time to wait before considering that messages on a screen where read.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// The time to keep an event highlighted after scrolling to it.
const HIGHLIGHT_TIMEOUT: Duration = Duration::from_secs(2);
/// The duration of the smooth scroll animation, in milliseconds.
const SCROLL_ANIMATION_DURATION: u32 = 350;

mod imp {
    use std::{
        cell::{Cell, OnceCell, RefCell},
        ops::ControlFlow,
    };

    use glib::subclass::{InitializingObject, Signal};

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate, glib::Properties)]
    #[template(resource = "/org/gnome/Fractal/ui/session_view/room_history/mod.ui")]
    #[properties(wrapper_type = super::RoomHistory)]
    pub struct RoomHistory {
        #[template_child]
        pub(super) header_bar: TemplateChild<adw::HeaderBar>,
        #[template_child]
        room_title: TemplateChild<RoomHistoryTitle>,
        #[template_child]
        room_menu: TemplateChild<gtk::MenuButton>,
        #[template_child]
        search_bar: TemplateChild<gtk::SearchBar>,
        #[template_child]
        search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        search_matches_label: TemplateChild<gtk::Label>,
        #[template_child]
        search_spinner: TemplateChild<adw::Spinner>,
        #[template_child]
        search_prev_button: TemplateChild<gtk::Button>,
        #[template_child]
        search_next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pending_knocks_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pinned_messages_button: TemplateChild<gtk::Button>,
        #[template_child]
        pinned_messages_count_label: TemplateChild<gtk::Label>,
        #[template_child]
        listview: TemplateChild<gtk::ListView>,
        #[template_child]
        content: TemplateChild<gtk::Widget>,
        #[template_child]
        scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        scroll_btn: TemplateChild<gtk::Button>,
        #[template_child]
        scroll_btn_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        selection_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        selection_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) message_toolbar: TemplateChild<MessageToolbar>,
        #[template_child]
        loading: TemplateChild<adw::Spinner>,
        #[template_child]
        error: TemplateChild<adw::StatusPage>,
        #[template_child]
        stack: TemplateChild<gtk::Stack>,
        #[template_child]
        drag_overlay: TemplateChild<DragOverlay>,
        /// The context menu for rows presenting an [`Event`].
        event_context_menu: OnceCell<EventActionsContextMenu>,
        /// The timeline currently displayed.
        #[property(get, set = Self::set_timeline, explicit_notify, nullable)]
        timeline: BoundObject<Timeline>,
        /// Whether this is the only view visible, i.e. there is no sidebar.
        #[property(get, set)]
        is_only_view: Cell<bool>,
        /// The members of the current room.
        ///
        /// We hold a strong reference here to keep the list in memory as long
        /// as the room is opened.
        room_members: RefCell<Option<MemberList>>,
        /// Whether the current room history scrolling is automatic.
        is_auto_scrolling: Cell<bool>,
        /// Whether the room history should stick to the newest message in the
        /// timeline.
        #[property(get)]
        is_sticky: Cell<bool>,
        /// The `GroupingListModel` used in the list view.
        grouping_model: OnceCell<GroupingListModel>,
        scroll_timeout: RefCell<Option<glib::SourceId>>,
        read_timeout: RefCell<Option<glib::SourceId>>,
        highlight_timeout: RefCell<Option<glib::SourceId>>,
        /// The event that is currently highlighted after scrolling to it.
        highlighted_event: RefCell<Option<TimelineEventItemId>>,
        scroll_animation: RefCell<Option<adw::TimedAnimation>>,
        scroll_animation_idle: RefCell<Option<glib::SourceId>>,
        room_handler: RefCell<Option<glib::SignalHandlerId>>,
        pinned_events_handler: RefCell<Option<glib::SignalHandlerId>>,
        permissions_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        membership_handler: RefCell<Option<glib::SignalHandlerId>>,
        join_rule_handler: RefCell<Option<glib::SignalHandlerId>>,
        knock_items_changed_handler: RefCell<Option<glib::SignalHandlerId>>,
        window_active_handler: RefCell<Option<glib::SignalHandlerId>>,
        timeline_items_handler: RefCell<Option<glib::SignalHandlerId>>,
        search_matches: RefCell<Vec<TimelineEventItemId>>,
        current_search_match: Cell<Option<usize>>,
        search_generation: Cell<u64>,
        search_paginating: Cell<bool>,
        selected_events: RefCell<HashSet<TimelineEventItemId>>,
        selection_anchor: RefCell<Option<TimelineEventItemId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RoomHistory {
        const NAME: &'static str = "ContentRoomHistory";
        type Type = super::RoomHistory;
        type ParentType = adw::Bin;

        #[allow(clippy::too_many_lines)]
        fn class_init(klass: &mut Self::Class) {
            VerificationInfoBar::ensure_type();

            Self::bind_template(klass);
            Self::bind_template_callbacks(klass);
            TemplateCallbacks::bind_template_callbacks(klass);

            klass.set_accessible_role(gtk::AccessibleRole::Group);

            klass.install_action_async("room-history.leave", None, |obj, _, _| async move {
                obj.imp().leave().await;
            });
            klass.install_action_async("room-history.join", None, |obj, _, _| async move {
                obj.imp().join().await;
            });
            klass.install_action_async("room-history.forget", None, |obj, _, _| async move {
                obj.imp().forget().await;
            });

            klass.install_action("room-history.details", None, |obj, _, _| {
                obj.imp().open_room_details(room_details::InitialView::None);
            });
            klass.install_action("room-history.invite-members", None, |obj, _, _| {
                obj.imp()
                    .open_room_details(room_details::InitialView::Subpage(
                        room_details::SubpageName::Invite,
                    ));
            });

            klass.install_action("room-history.toggle-search", None, |obj, _, _| {
                obj.imp().toggle_search();
            });
            klass.install_action("room-history.pinned-messages", None, |obj, _, _| {
                obj.imp().view_pinned_messages();
            });
            klass.add_binding_action(
                gdk::Key::f,
                gdk::ModifierType::CONTROL_MASK,
                "room-history.toggle-search",
            );

            klass.install_action(
                "room-history.scroll-to-event",
                Some(&TimelineEventItemId::static_variant_type()),
                |obj, _, v| {
                    let Some(event_key) = v.and_then(TimelineEventItemId::from_variant) else {
                        error!("Could not parse event identifier to scroll to");
                        return;
                    };

                    obj.imp().scroll_to_event(&event_key);
                },
            );

            klass.install_action(
                "room-history.reply",
                Some(&String::static_variant_type()),
                |obj, _, v| {
                    let Some(event_id) = v
                        .and_then(String::from_variant)
                        .and_then(|s| EventId::parse(s).ok())
                    else {
                        error!("Could not parse event ID to reply to");
                        return;
                    };

                    let Some(event) = obj.timeline().and_then(|timeline| {
                        timeline.event_by_identifier(&TimelineEventItemId::EventId(event_id))
                    }) else {
                        warn!("Could not find event to reply to");
                        return;
                    };

                    obj.imp().message_toolbar.set_reply_to(event);
                },
            );

            klass.install_action(
                "room-history.edit",
                Some(&String::static_variant_type()),
                |obj, _, v| {
                    let Some(event_id) = v
                        .and_then(String::from_variant)
                        .and_then(|s| EventId::parse(s).ok())
                    else {
                        error!("Could not parse event ID to edit");
                        return;
                    };

                    let Some(event) = obj.timeline().and_then(|timeline| {
                        timeline.event_by_identifier(&TimelineEventItemId::EventId(event_id))
                    }) else {
                        warn!("Could not find event to edit");
                        return;
                    };

                    obj.imp().message_toolbar.set_edit(&event);
                },
            );

            klass.install_action("room-history.edit-latest-message", None, |obj, _, _| {
                let Some(timeline) = obj.timeline() else {
                    return;
                };

                let own_member = timeline.room().own_member();
                let own_user_id = own_member.user_id();

                // Find the latest editable message that was sent by our user.
                let Some(event) = timeline
                    .items()
                    .iter::<glib::Object>()
                    .rev()
                    .find_map(|item| {
                        item.ok().and_downcast::<Event>().filter(|event| {
                            event.sender_id() == *own_user_id
                                && event.event_id().is_some()
                                && event.message().is_some_and(|message| {
                                    matches!(
                                        message.msgtype(),
                                        MessageType::Text(_) | MessageType::Emote(_)
                                    )
                                })
                        })
                    })
                else {
                    warn!("Could not find latest event to edit");
                    return;
                };

                obj.imp().message_toolbar.set_edit(&event);
            });
        }

        fn instance_init(obj: &InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for RoomHistory {
        fn signals() -> &'static [Signal] {
            static SIGNALS: LazyLock<Vec<Signal>> = LazyLock::new(|| {
                vec![
                    Signal::builder("selection-changed").build(),
                    Signal::builder("highlighted-event-changed").build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();

            self.init_listview();
            self.init_drop_target();
            self.init_search();
            self.init_selection_keys();

            self.scroll_btn_revealer
                .connect_child_revealed_notify(|revealer| {
                    // Hide the revealer when we don't want to show the child
                    // and the animation is finished.
                    if !revealer.reveals_child() && !revealer.is_child_revealed() {
                        revealer.set_visible(false);
                    }
                });

            self.obj().connect_root_notify(|obj| {
                let imp = obj.imp();

                let Some(window) = imp.parent_window() else {
                    return;
                };

                let active_handler = window.connect_is_active_notify(clone!(
                    #[weak]
                    imp,
                    move |window| {
                        if !window.is_active() {
                            return;
                        }

                        // When the window becomes active, trigger a read
                        // receipt update.
                        imp.trigger_read_receipts_update();
                    }
                ));
                imp.window_active_handler.replace(Some(active_handler));
            });
        }

        fn dispose(&self) {
            self.cancel_scroll_animation();
            self.disconnect_all();

            if let Some(handler) = self.window_active_handler.take()
                && let Some(window) = self.parent_window()
            {
                window.disconnect(handler);
            }
        }
    }

    impl WidgetImpl for RoomHistory {
        fn grab_focus(&self) -> bool {
            if self.message_toolbar.grab_focus() {
                true
            } else {
                self.room_title.grab_focus()
            }
        }

        fn map(&self) {
            self.parent_map();

            // When the room history becomes mapped, trigger a read receipt
            // update.
            self.trigger_read_receipts_update();
        }
    }

    impl BinImpl for RoomHistory {}

    #[gtk::template_callbacks]
    impl RoomHistory {
        /// Initialize the list view.
        fn init_listview(&self) {
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(move |_, list_item| {
                let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                    error!("List item factory did not receive a list item: {list_item:?}");
                    return;
                };

                list_item.set_activatable(false);
                list_item.set_selectable(false);
            });
            factory.connect_bind(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_, list_item| {
                    let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                        error!("List item factory did not receive a list item: {list_item:?}");
                        return;
                    };

                    imp.bind_list_item_to_item(list_item);
                }
            ));
            self.listview.set_factory(Some(&factory));

            // Needed to use the natural height of GtkPictures
            self.listview
                .set_vscroll_policy(gtk::ScrollablePolicy::Natural);

            let selection_model = gtk::NoSelection::new(Some(self.grouping_model().clone()));
            self.listview.set_model(Some(&selection_model));

            self.set_sticky(true);
            let adj = self.listview.vadjustment().unwrap();

            adj.connect_value_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.scroll_value_changed();
                }
            ));
            adj.connect_upper_notify(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.scroll_max_value_changed();
                }
            ));
            adj.connect_page_size_notify(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.scroll_max_value_changed();
                }
            ));
        }

        /// Initialize the drop target.
        fn init_drop_target(&self) {
            let target = gtk::DropTarget::new(
                gio::File::static_type(),
                gdk::DragAction::COPY | gdk::DragAction::MOVE,
            );

            target.connect_drop(clone!(
                #[weak(rename_to = imp)]
                self,
                #[upgrade_or]
                false,
                move |_, value, _, _| {
                    match value.get::<gio::File>() {
                        Ok(file) => {
                            spawn!(async move {
                                imp.message_toolbar.send_file(file).await;
                            });
                            true
                        }
                        Err(error) => {
                            warn!("Could not get file from drop: {error:?}");
                            toast!(imp.obj(), gettext("Error getting file from drop"));

                            false
                        }
                    }
                }
            ));

            self.drag_overlay.set_drop_target(target);
        }

        /// Disconnect all the signals.
        fn disconnect_all(&self) {
            if let Some(room) = self.room() {
                if let Some(handler) = self.room_handler.take() {
                    room.disconnect(handler);
                }
                if let Some(handler) = self.pinned_events_handler.take() {
                    room.disconnect(handler);
                }

                let permissions = room.permissions();
                for handler in self.permissions_handlers.take() {
                    permissions.disconnect(handler);
                }

                if let Some(handler) = self.membership_handler.take() {
                    room.own_member().disconnect(handler);
                }
                if let Some(handler) = self.join_rule_handler.take() {
                    room.join_rule().disconnect(handler);
                }
            }

            if let Some(members) = self.room_members.take()
                && let Some(handler) = self.knock_items_changed_handler.take()
            {
                members
                    .membership_list(MembershipListKind::Knock)
                    .disconnect(handler);
            }

            if let Some(timeline) = self.timeline.obj()
                && let Some(handler) = self.timeline_items_handler.take()
            {
                timeline.items().disconnect(handler);
            }

            self.timeline.disconnect_signals();
        }

        /// Set the timeline currently displayed.
        #[allow(clippy::too_many_lines)]
        fn set_timeline(&self, timeline: Option<Timeline>) {
            if self.timeline.obj() == timeline {
                return;
            }

            self.message_toolbar.cancel_voice_recording();
            self.cancel_scroll_animation();
            self.disconnect_all();
            self.search_bar.set_search_mode(false);
            self.clear_selection();
            self.clear_highlighted_event();
            self.search_generation
                .set(self.search_generation.get().wrapping_add(1));
            self.search_paginating.set(false);
            self.search_spinner.set_visible(false);
            self.search_matches.borrow_mut().clear();
            self.current_search_match.set(None);
            if let Some(source_id) = self.scroll_timeout.take() {
                source_id.remove();
            }
            if let Some(source_id) = self.read_timeout.take() {
                source_id.remove();
            }

            if let Some(timeline) = timeline {
                let room = timeline.room();

                // Keep a strong reference to the members list before changing
                // the model, so all events use the same list.
                let room_members = room.get_or_create_members();

                let knock_items_changed_handler = room_members
                    .membership_list(MembershipListKind::Knock)
                    .connect_items_changed(clone!(
                        #[weak(rename_to = imp)]
                        self,
                        move |_, _, _, _| {
                            imp.update_pending_knocks();
                        }
                    ));
                self.knock_items_changed_handler
                    .replace(Some(knock_items_changed_handler));

                self.room_members.replace(Some(room_members));

                let membership_handler = room.own_member().connect_membership_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_room_menu();
                    }
                ));
                self.membership_handler.replace(Some(membership_handler));

                let join_rule_handler = room.join_rule().connect_we_can_join_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_room_menu();
                    }
                ));
                self.join_rule_handler.replace(Some(join_rule_handler));

                let can_invite_handler = room.permissions().connect_can_invite_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_invite_action();
                    }
                ));
                let changed_handler = room.permissions().connect_changed(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_pending_knocks();
                    }
                ));
                self.permissions_handlers
                    .replace(vec![can_invite_handler, changed_handler]);

                let is_direct_handler = room.connect_is_direct_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_invite_action();
                    }
                ));

                self.room_handler.replace(Some(is_direct_handler));

                let pinned_handler = room.connect_pinned_events_count_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_pinned_messages();
                    }
                ));
                self.pinned_events_handler.replace(Some(pinned_handler));

                let room_for_pins = room.clone();
                spawn!(glib::Priority::DEFAULT_IDLE, async move {
                    room_for_pins.load_pinned_events().await;
                });

                let empty_handler = timeline.connect_is_empty_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_| {
                        imp.update_view();
                    }
                ));

                let state_handler = timeline.connect_state_notify(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |timeline| {
                        imp.update_view();

                        // Always test if we need to load more when the timeline
                        // is ready. This is mostly to make sure that we load
                        // events if the timeline was not initialized when the
                        // room was opened.
                        if timeline.state() == LoadingState::Ready {
                            imp.load_more_events_if_needed();
                        }
                    }
                ));

                self.timeline
                    .set(timeline.clone(), vec![empty_handler, state_handler]);

                let items_handler = timeline.items().connect_items_changed(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |_, _, _, _| {
                        if imp.search_bar.is_search_mode() {
                            imp.update_search_matches(false);
                        }
                    }
                ));
                self.timeline_items_handler.replace(Some(items_handler));

                timeline.remove_empty_typing_row();
                self.grouping_model().set_model(Some(timeline.items()));

                self.trigger_read_receipts_update();
                self.scroll_down();
            } else {
                self.grouping_model().set_model(None::<gio::ListModel>);
            }

            self.update_view();
            self.load_more_events_if_needed();
            self.update_room_menu();
            self.update_invite_action();
            self.update_pending_knocks();
            self.update_pinned_messages();

            self.obj().notify_timeline();
        }

        /// The room of the current timeline, if any.
        pub(super) fn room(&self) -> Option<Room> {
            self.timeline.obj().map(|timeline| timeline.room())
        }

        /// The `GroupingListModel` used in the list view.
        fn grouping_model(&self) -> &GroupingListModel {
            self.grouping_model.get_or_init(|| {
                // `GroupingListModel` invokes the predicate with `(newer, older)`.
                GroupingListModel::new(|newer, older| {
                    let (Some(newer), Some(older)) =
                        (newer.downcast_ref::<Event>(), older.downcast_ref::<Event>())
                    else {
                        return false;
                    };

                    (older.is_state_group_event() && newer.is_state_group_event())
                        || older.can_group_as_media_with(newer)
                })
            })
        }

        /// Bind the given `GtkListItem` to its item.
        fn bind_list_item_to_item(&self, list_item: &gtk::ListItem) {
            let Some(item) = list_item.item() else {
                error!("List item does not have an item",);
                list_item.set_child(None::<&gtk::Widget>);
                return;
            };

            if let Some(event) = item.downcast_ref::<Event>() {
                let child = list_item.child_or_else::<EventRow>(|| EventRow::new(&self.obj()));
                child.set_event(Some(event.clone()));
            } else if let Some(virtual_item) = item.downcast_ref::<VirtualItem>() {
                set_virtual_item_child(list_item, virtual_item);
            } else if let Some(group) = item.downcast_ref::<GroupingListGroup>() {
                let is_media_group = group
                    .item(0)
                    .and_downcast::<Event>()
                    .is_some_and(|event| event.is_media_group_event());

                if is_media_group {
                    let child = list_item
                        .child_or_else::<MediaGroupRow>(|| MediaGroupRow::new(&self.obj()));
                    child.set_group(Some(group.clone()));
                } else {
                    let child = list_item.child_or_default::<StateGroupRow>();
                    child.set_group(Some(group.clone()));
                }
            } else {
                error!("Could not build widget for unsupported room history item: {item:?}");
            }
        }

        /// Handle when the scroll value changed.
        fn scroll_value_changed(&self) {
            let is_at_bottom = self.is_at_bottom();

            if self.is_auto_scrolling.get() && !is_at_bottom {
                // Force to scroll to the very bottom.
                self.scrolled_window
                    .emit_scroll_child(gtk::ScrollType::End, false);
            } else {
                self.set_is_auto_scrolling(false);
                self.set_sticky(is_at_bottom);
                self.update_scroll_btn();

                // Remove the typing row if the user scrolls up.
                if !is_at_bottom && let Some(timeline) = self.timeline.obj() {
                    timeline.remove_empty_typing_row();
                }

                self.trigger_read_receipts_update();
                self.load_more_events_if_needed();
            }
        }

        /// Handle when the maximum scroll value changed.
        fn scroll_max_value_changed(&self) {
            if self.is_auto_scrolling.get() {
                // We are handling it.
                return;
            }

            if self.is_sticky.get() {
                self.scroll_down();
            } else {
                self.update_scroll_btn();
            }

            self.load_more_events_if_needed();
        }

        /// Set whether the room history should stick to the newest message in
        /// the timeline.
        pub(super) fn set_sticky(&self, is_sticky: bool) {
            if self.is_sticky.get() == is_sticky {
                return;
            }

            self.is_sticky.set(is_sticky);
            self.obj().notify_is_sticky();
        }

        /// Set whether the current room history scrolling is automatic.
        fn set_is_auto_scrolling(&self, is_auto: bool) {
            if self.is_auto_scrolling.get() == is_auto {
                return;
            }

            self.is_auto_scrolling.set(is_auto);
        }

        /// Scroll to the bottom of the timeline.
        #[template_callback]
        fn scroll_down(&self) {
            if self.is_at_bottom() {
                // Nothing to do.
                return;
            }

            self.set_is_auto_scrolling(true);

            let n_items = self.grouping_model().n_items();

            if n_items > 0 {
                // Wait until the next tick, to make sure that the GtkListView
                // has created the item before focusing it.
                glib::idle_add_local_once(clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move || {
                        imp.listview
                            .scroll_to(n_items - 1, gtk::ListScrollFlags::FOCUS, None);
                    }
                ));
            }
        }

        /// Whether the list view is scrolled at the bottom.
        pub(super) fn is_at_bottom(&self) -> bool {
            let adj = self
                .listview
                .vadjustment()
                .expect("GtkListView has a vadjustment");
            (adj.value() + adj.page_size() - adj.upper()).abs() < 0.0001
        }

        /// Update the visibility of the scroll button.
        fn update_scroll_btn(&self) {
            let is_at_bottom = self.is_at_bottom();

            if !is_at_bottom {
                // Show the revealer so we can reveal the button.
                self.scroll_btn_revealer.set_visible(true);
            }

            self.scroll_btn_revealer.set_reveal_child(!is_at_bottom);
        }

        /// Update the room menu for the current state.
        fn update_room_menu(&self) {
            let Some(room) = self.room() else {
                self.room_menu.set_visible(false);
                return;
            };

            let obj = self.obj();
            let membership = room.own_member().membership();
            obj.action_set_enabled("room-history.leave", membership == Membership::Join);
            obj.action_set_enabled(
                "room-history.join",
                membership == Membership::Leave && room.join_rule().we_can_join(),
            );
            obj.action_set_enabled(
                "room-history.forget",
                matches!(membership, Membership::Leave | Membership::Ban),
            );

            self.room_menu.set_visible(true);
        }

        /// Update the view for the current state.
        fn update_view(&self) {
            let Some(timeline) = self.timeline.obj() else {
                return;
            };

            let visible_child_name = if timeline.is_empty() {
                if timeline.state() == LoadingState::Error {
                    "error"
                } else {
                    "loading"
                }
            } else {
                "content"
            };
            self.stack.set_visible_child_name(visible_child_name);
        }

        /// Whether we need to load more events at the start of the timeline.
        fn needs_more_events_at_the_start(&self) -> bool {
            if self.grouping_model().n_items() == 0 {
                // We definitely want events if the history is empty.
                return true;
            }

            // Load more messages when the user gets close to the top of the
            // known room history. Use the page size twice to detect if the user
            // gets close to the top.
            let adj = self
                .listview
                .vadjustment()
                .expect("GtkListView has a vadjustment");
            adj.value() < adj.page_size() * 2.0
        }

        /// Load more events in the history if needed.
        fn load_more_events_if_needed(&self) {
            if self.needs_more_events_at_the_start() {
                self.load_more_events_at_the_start();
            }
        }

        /// Load more events at the beginning of the history.
        fn load_more_events_at_the_start(&self) {
            let Some(timeline) = self.timeline.obj() else {
                return;
            };

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    timeline
                        .paginate_backwards(clone!(
                            #[weak]
                            imp,
                            #[upgrade_or]
                            ControlFlow::Break(()),
                            move || {
                                if imp.needs_more_events_at_the_start() {
                                    ControlFlow::Continue(())
                                } else {
                                    ControlFlow::Break(())
                                }
                            }
                        ))
                        .await;
                }
            ));
        }

        /// Load more events in the history, regardless of if we need them.
        ///
        /// This should only be used to try to fix timeline loading errors.
        #[template_callback]
        fn load_more_events(&self) {
            self.load_more_events_at_the_start();
        }

        /// Find the position of the event with the given identifier in the
        /// grouped list model (matching standalone events and events inside
        /// grouped rows such as media albums or state groups).
        fn find_grouped_event_position(&self, key: &TimelineEventItemId) -> Option<u32> {
            let model = self.grouping_model();
            for (pos, item) in model.iter::<glib::Object>().enumerate() {
                let Ok(item) = item else {
                    continue;
                };
                if let Some(event) = item.downcast_ref::<Event>() {
                    if event.matches_identifier(key) {
                        return Some(pos as u32);
                    }
                } else if let Some(group) = item.downcast_ref::<GroupingListGroup>()
                    && group.iter::<glib::Object>().any(|child| {
                        child
                            .ok()
                            .and_downcast::<Event>()
                            .is_some_and(|event| event.matches_identifier(key))
                    })
                {
                    return Some(pos as u32);
                }
            }
            None
        }

        /// Scroll to the event with the given identifier.
        fn scroll_to_event(&self, key: &TimelineEventItemId) {
            if let Some(pos) = self.find_grouped_event_position(key) {
                self.highlight_event(key);
                self.smooth_scroll_to_position(pos);
            }
        }

        /// Cancel any ongoing smooth scroll animation or pending scroll
        /// measurement.
        fn cancel_scroll_animation(&self) {
            if let Some(source_id) = self.scroll_animation_idle.take() {
                source_id.remove();
            }
            if let Some(animation) = self.scroll_animation.borrow_mut().take() {
                animation.pause();
            }
        }

        /// Smoothly scroll to the item at the given position.
        fn smooth_scroll_to_position(&self, pos: u32) {
            self.cancel_scroll_animation();
            self.set_is_auto_scrolling(false);

            let Some(adj) = self.listview.vadjustment() else {
                return;
            };
            let start = adj.value();

            // Let the list view compute the target position. `scroll_to` applies
            // the adjustment during layout, so wait for an idle callback before
            // reading it, then restore the starting position and animate.
            self.listview
                .scroll_to(pos, gtk::ListScrollFlags::NONE, None);

            let source_id = glib::idle_add_local_once(clone!(
                #[weak(rename_to = imp)]
                self,
                move || {
                    imp.scroll_animation_idle.take();
                    imp.animate_scroll_to_position(pos, start);
                }
            ));
            self.scroll_animation_idle.replace(Some(source_id));
        }

        /// Animate the scroll to the item at the given position.
        fn animate_scroll_to_position(&self, pos: u32, start: f64) {
            let Some(adj) = self.listview.vadjustment() else {
                return;
            };
            let target = adj.value();

            if (target - start).abs() < 0.5 {
                self.listview
                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                return;
            }

            adj.set_value(start);

            let animation_target = adw::CallbackAnimationTarget::new({
                let adj = adj.clone();
                move |value| {
                    adj.set_value(value);
                }
            });
            let animation = adw::TimedAnimation::new(
                &*self.obj(),
                start,
                target,
                SCROLL_ANIMATION_DURATION,
                animation_target,
            );
            animation.set_easing(adw::Easing::EaseInOutCubic);
            animation.set_follow_enable_animations_setting(true);
            animation.connect_done(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.scroll_animation.take();
                    if let Some(adj) = imp.listview.vadjustment() {
                        adj.set_value(target);
                    }
                    imp.listview
                        .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                }
            ));

            self.scroll_animation.replace(Some(animation.clone()));
            animation.play();
        }

        /// Highlight the event with the given identifier for a short time.
        fn highlight_event(&self, key: &TimelineEventItemId) {
            if let Some(source_id) = self.highlight_timeout.take() {
                source_id.remove();
            }

            self.highlighted_event.replace(Some(key.clone()));
            self.obj()
                .emit_by_name::<()>("highlighted-event-changed", &[]);

            self.highlight_timeout
                .replace(Some(glib::timeout_add_local_once(
                    HIGHLIGHT_TIMEOUT,
                    clone!(
                        #[weak(rename_to = imp)]
                        self,
                        move || {
                            imp.highlight_timeout.take();
                            imp.clear_highlighted_event();
                        }
                    ),
                )));
        }

        /// Clear the highlighted event, if any.
        fn clear_highlighted_event(&self) {
            if let Some(source_id) = self.highlight_timeout.take() {
                source_id.remove();
            }

            if self.highlighted_event.borrow_mut().take().is_some() {
                self.obj()
                    .emit_by_name::<()>("highlighted-event-changed", &[]);
            }
        }

        /// Whether the given event is currently highlighted.
        pub(super) fn is_event_highlighted(&self, event: &Event) -> bool {
            self.highlighted_event
                .borrow()
                .as_ref()
                .is_some_and(|id| event.matches_identifier(id))
        }

        /// The ancestor window of the room history.
        fn parent_window(&self) -> Option<Window> {
            self.obj().root().and_downcast()
        }

        /// Whether the room history is active.
        ///
        /// It means that the ancestor window is active and the room history is
        /// mapped.
        fn is_active(&self) -> bool {
            self.parent_window()
                .is_some_and(|window| window.is_active())
                && self.obj().is_mapped()
        }

        /// Trigger the process to update read receipts.
        fn trigger_read_receipts_update(&self) {
            let Some(timeline) = self.timeline.obj() else {
                return;
            };

            if !timeline.is_empty() {
                if let Some(source_id) = self.scroll_timeout.take() {
                    source_id.remove();
                }
                if let Some(source_id) = self.read_timeout.take() {
                    source_id.remove();
                }

                if !self.is_active() {
                    return;
                }

                // Only send read receipt when scrolling stopped.
                self.scroll_timeout
                    .replace(Some(glib::timeout_add_local_once(
                        SCROLL_TIMEOUT,
                        clone!(
                            #[weak(rename_to = imp)]
                            self,
                            move || {
                                imp.update_read_receipts();
                            }
                        ),
                    )));
            }
        }

        /// Update the read receipts.
        fn update_read_receipts(&self) {
            self.scroll_timeout.take();

            if let Some(source_id) = self.read_timeout.take() {
                source_id.remove();
            }

            if !self.is_active() {
                return;
            }

            self.read_timeout.replace(Some(glib::timeout_add_local_once(
                READ_TIMEOUT,
                clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move || {
                        imp.update_read_marker();
                    }
                ),
            )));

            let Some(position) = self.receipt_position() else {
                return;
            };

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    let Some(room) = imp.room() else { return };
                    room.send_receipt(ReceiptType::Read, position).await;
                }
            ));
        }

        /// Update the read marker.
        fn update_read_marker(&self) {
            self.read_timeout.take();

            if !self.is_active() {
                return;
            }

            let Some(position) = self.receipt_position() else {
                return;
            };

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    let Some(room) = imp.room() else { return };
                    room.send_receipt(ReceiptType::FullyRead, position).await;
                }
            ));
        }

        /// The position where a receipt should point to.
        fn receipt_position(&self) -> Option<ReceiptPosition> {
            let position = if self.is_at_bottom() {
                ReceiptPosition::End
            } else {
                ReceiptPosition::Event(self.last_visible_event_id()?)
            };

            Some(position)
        }

        /// Get the ID of the last visible event in the room history.
        fn last_visible_event_id(&self) -> Option<OwnedEventId> {
            let listview = &*self.listview;
            let mut child = listview.last_child();
            // The visible part of the listview spans between 0 and max.
            let max = listview.height() as f32;

            while let Some(item) = child {
                // Vertical position of the top of the item.
                let top_pos = item
                    .compute_point(listview, &graphene::Point::new(0.0, 0.0))
                    .unwrap()
                    .y();
                // Vertical position of the bottom of the item.
                let bottom_pos = item
                    .compute_point(listview, &graphene::Point::new(0.0, item.height() as f32))
                    .unwrap()
                    .y();

                let top_in_view = top_pos > 0.0 && top_pos <= max;
                let bottom_in_view = bottom_pos > 0.0 && bottom_pos <= max;
                // If a message is too big and takes more space than the current
                // view.
                let content_in_view = top_pos <= max && bottom_pos > 0.0;
                if (top_in_view || bottom_in_view || content_in_view)
                    && let Some(event_id) = item
                        .first_child()
                        .and_downcast::<EventRow>()
                        .and_then(|row| row.event())
                        .and_then(|event| event.event_id())
                {
                    return Some(event_id);
                }

                child = item.prev_sibling();
            }

            None
        }

        /// Leave the room.
        async fn leave(&self) {
            let Some(room) = self.room() else {
                return;
            };

            if confirm_leave_room_dialog(&room, &*self.obj())
                .await
                .is_none()
            {
                return;
            }

            if room
                .change_category(TargetRoomCategory::Left)
                .await
                .is_err()
            {
                toast!(
                    self.obj(),
                    gettext(
                        // Translators: Do NOT translate the content between '{' and '}', this is a variable name.
                        "Could not leave {room}",
                    ),
                    @room,
                );
            }
        }

        /// Join the room.
        async fn join(&self) {
            let Some(room) = self.room() else {
                return;
            };

            if room
                .change_category(TargetRoomCategory::Normal)
                .await
                .is_err()
            {
                toast!(
                    self.obj(),
                    gettext(
                        // Translators: Do NOT translate the content between '{' and '}', this is a
                        // variable name.
                        "Could not join {room}",
                    ),
                    @room,
                );
            }
        }

        /// Forget the room.
        async fn forget(&self) {
            let Some(room) = self.room() else {
                return;
            };

            if room.forget().await.is_err() {
                toast!(
                    self.obj(),
                    // Translators: Do NOT translate the content between '{' and '}', this is a variable name.
                    gettext("Could not forget {room}"),
                    @room,
                );
            }
        }

        // Update the invite action according to the current state.
        fn update_invite_action(&self) {
            let Some(room) = self.room() else {
                return;
            };

            // Enable the invite action when we can invite but it is not a
            // direct room.
            let can_invite = !room.is_direct() && room.permissions().can_invite();

            self.obj()
                .action_set_enabled("room-history.invite-members", can_invite);
        }

        // Update the pending knocks according to the current state.
        fn update_pending_knocks(&self) {
            if self.room().is_none_or(|room| {
                let permissions = room.permissions();
                !permissions.is_allowed_to(PowerLevelAction::Invite)
                    && !permissions.is_allowed_to(PowerLevelAction::Kick)
                    && !permissions.is_allowed_to(PowerLevelAction::Ban)
            }) {
                // Our user cannot act on the knock.
                self.pending_knocks_banner.set_revealed(false);
                return;
            }

            let Some(members) = self.room_members.borrow().clone() else {
                self.pending_knocks_banner.set_revealed(false);
                return;
            };

            let n = members.membership_list(MembershipListKind::Knock).n_items();
            let reveal = n > 0;

            if reveal {
                self.pending_knocks_banner.set_title(&ngettext_f(
                    // Translators: Do NOT translate the content between '{' and
                    // '}', this is a variable name.
                    "There is a pending invite request",
                    "There are {n} pending invite requests",
                    n,
                    &[("n", &n.to_string())],
                ));
            }

            self.pending_knocks_banner.set_revealed(reveal);
        }

        /// The context menu for rows presenting an [`Event`].
        pub(super) fn event_context_menu(&self) -> &EventActionsContextMenu {
            self.event_context_menu.get_or_init(Default::default)
        }

        /// Opens the room details with the given initial view.
        fn open_room_details(&self, initial_view: room_details::InitialView) {
            let Some(room) = self.room() else {
                return;
            };

            let window =
                RoomDetails::new(self.obj().root().and_downcast_ref(), &room, initial_view);

            window.present();
        }

        /// View the list of pending knock requests.
        #[template_callback]
        fn view_pending_knocks(&self) {
            self.open_room_details(room_details::InitialView::Members(
                MembershipListKind::Knock,
            ));
        }

        /// Update the pinned messages header button and room menu action
        /// according to the current room's pinned count.
        fn update_pinned_messages(&self) {
            let count = self.room().map_or(0, |room| room.pinned_events_count());
            let has_pinned = count > 0;

            self.obj()
                .action_set_enabled("room-history.pinned-messages", has_pinned);
            self.pinned_messages_button.set_visible(has_pinned);

            if has_pinned {
                let tooltip = ngettext_f(
                    // Translators: Do NOT translate the content between '{' and '}',
                    // this is a variable name.
                    "1 pinned message",
                    "{n} pinned messages",
                    count,
                    &[("n", &count.to_string())],
                );
                self.pinned_messages_count_label
                    .set_label(&count.to_string());
                self.pinned_messages_button.set_tooltip_text(Some(&tooltip));
            }
        }

        /// Open the dialog displaying pinned messages for the current room.
        fn view_pinned_messages(&self) {
            let Some(room) = self.room() else {
                return;
            };

            let dialog = PinnedMessagesDialog::new(
                &room,
                clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move |event_id| {
                        let key = TimelineEventItemId::EventId(event_id);
                        if imp.find_grouped_event_position(&key).is_some() {
                            imp.scroll_to_event(&key);
                        } else {
                            toast!(
                                imp.obj(),
                                gettext("Pinned message is outside currently loaded history")
                            );
                        }
                    }
                ),
            );
            dialog.present(Some(&*self.obj()));
        }

        /// Initialize in-chat search bar and signals.
        fn init_search(&self) {
            self.search_bar.connect_entry(&*self.search_entry);

            self.search_bar.connect_search_mode_enabled_notify(clone!(
                #[weak(rename_to = imp)]
                self,
                move |bar| {
                    if bar.is_search_mode() {
                        imp.search_entry.grab_focus();
                        imp.update_search_matches(true);
                    } else {
                        imp.search_generation
                            .set(imp.search_generation.get().wrapping_add(1));
                        imp.search_paginating.set(false);
                        imp.search_spinner.set_visible(false);
                        imp.search_entry.set_text("");
                        imp.search_matches.borrow_mut().clear();
                        imp.current_search_match.set(None);
                        imp.search_matches_label.set_visible(false);
                    }
                }
            ));

            self.search_entry.connect_search_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.update_search_matches(true);
                    imp.start_background_search_pagination();
                }
            ));

            self.search_entry.connect_activate(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.navigate_search(-1);
                }
            ));

            self.search_prev_button.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.navigate_search(-1);
                }
            ));

            self.search_next_button.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.navigate_search(1);
                }
            ));
        }

        /// Toggle the in-chat search bar.
        fn toggle_search(&self) {
            let active = !self.search_bar.is_search_mode();
            self.search_bar.set_search_mode(active);
            if active {
                self.search_entry.grab_focus();
            }
        }

        /// Recompute matches for the current search query across loaded
        /// timeline items.
        fn update_search_matches(&self, jump_to_newest: bool) {
            let query = secular::normalized_lower_lay_string(&self.search_entry.text());
            let query = query.trim();

            if query.is_empty() {
                self.search_matches.borrow_mut().clear();
                self.current_search_match.set(None);
                self.search_matches_label.set_visible(false);
                self.search_prev_button.set_sensitive(false);
                self.search_next_button.set_sensitive(false);
                return;
            }

            let Some(timeline) = self.timeline.obj() else {
                return;
            };

            let prev_selected = self
                .current_search_match
                .get()
                .and_then(|idx| self.search_matches.borrow().get(idx).cloned());

            let matches: Vec<TimelineEventItemId> = timeline
                .items()
                .iter::<glib::Object>()
                .filter_map(|item| {
                    let event = item.ok()?.downcast::<Event>().ok()?;
                    let text = event_searchable_text(&event)?;
                    let normalized = secular::normalized_lower_lay_string(&text);
                    normalized.contains(query).then(|| event.identifier())
                })
                .collect();

            let next_idx = if matches.is_empty() {
                None
            } else if jump_to_newest {
                Some(matches.len() - 1)
            } else if let Some(ref prev_id) = prev_selected
                && let Some(pos) = matches.iter().position(|id| id == prev_id)
            {
                Some(pos)
            } else {
                Some(matches.len() - 1)
            };

            self.search_matches.replace(matches);
            self.current_search_match.set(next_idx);
            self.update_search_ui();

            if (jump_to_newest || prev_selected.is_none())
                && let Some(idx) = next_idx
            {
                self.scroll_to_search_match(idx);
            }
        }

        /// Move to the previous (`-1`, older) or next (`+1`, newer) match.
        fn navigate_search(&self, delta: isize) {
            let len = self.search_matches.borrow().len();
            if len == 0 {
                return;
            }

            let current = self.current_search_match.get().unwrap_or(len - 1);
            let next = ((current as isize + delta).rem_euclid(len as isize)) as usize;
            self.current_search_match.set(Some(next));
            self.update_search_ui();
            self.scroll_to_search_match(next);
        }

        /// Update the search counter label and navigation buttons.
        fn update_search_ui(&self) {
            let len = self.search_matches.borrow().len();
            let has_matches = len > 0;
            self.search_prev_button.set_sensitive(has_matches);
            self.search_next_button.set_sensitive(has_matches);

            if self.search_entry.text().trim().is_empty() {
                self.search_matches_label.set_visible(false);
            } else if let Some(idx) = self.current_search_match.get()
                && has_matches
            {
                self.search_matches_label
                    .set_text(&format!("{} / {len}", idx + 1));
                self.search_matches_label.set_visible(true);
            } else {
                self.search_matches_label.set_text(&gettext("No matches"));
                self.search_matches_label.set_visible(true);
            }
        }

        /// Scroll the timeline to the match at `index`.
        fn scroll_to_search_match(&self, index: usize) {
            let Some(id) = self.search_matches.borrow().get(index).cloned() else {
                return;
            };
            self.scroll_to_event(&id);
        }

        /// Continuously paginate backwards in the background while a search
        /// query is active, updating matches as older history arrives.
        fn start_background_search_pagination(&self) {
            let query_empty = self.search_entry.text().trim().is_empty();
            if query_empty || !self.search_bar.is_search_mode() {
                self.search_generation
                    .set(self.search_generation.get().wrapping_add(1));
                self.search_paginating.set(false);
                self.search_spinner.set_visible(false);
                return;
            }

            if self.search_paginating.get() {
                return;
            }

            let Some(timeline) = self.timeline.obj() else {
                self.search_spinner.set_visible(false);
                return;
            };

            let generation = self.search_generation.get().wrapping_add(1);
            self.search_generation.set(generation);
            self.search_paginating.set(true);
            self.search_spinner.set_visible(true);

            spawn!(clone!(
                #[weak(rename_to = imp)]
                self,
                async move {
                    timeline
                        .paginate_backwards(clone!(
                            #[weak]
                            imp,
                            #[upgrade_or]
                            ControlFlow::Break(()),
                            move || {
                                if imp.search_generation.get() == generation
                                    && imp.search_bar.is_search_mode()
                                    && !imp.search_entry.text().trim().is_empty()
                                {
                                    ControlFlow::Continue(())
                                } else {
                                    ControlFlow::Break(())
                                }
                            }
                        ))
                        .await;

                    if imp.search_generation.get() == generation {
                        imp.search_paginating.set(false);
                        imp.search_spinner.set_visible(false);
                    }
                }
            ));
        }

        /// Initialize keyboard shortcuts for multi-message selection.
        fn init_selection_keys(&self) {
            let controller = gtk::EventControllerKey::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            controller.connect_key_pressed(clone!(
                #[weak(rename_to = imp)]
                self,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, modifier| {
                    if !imp.is_selection_mode() {
                        return glib::Propagation::Proceed;
                    }

                    if key == gdk::Key::Escape && !imp.search_bar.is_search_mode() {
                        imp.clear_selection();
                        return glib::Propagation::Stop;
                    }

                    let is_ctrl_c = modifier.contains(gdk::ModifierType::CONTROL_MASK)
                        && !modifier.contains(gdk::ModifierType::SHIFT_MASK)
                        && !modifier.contains(gdk::ModifierType::ALT_MASK)
                        && matches!(key, gdk::Key::c | gdk::Key::C);

                    if is_ctrl_c {
                        let editing_text = imp
                            .obj()
                            .root()
                            .and_then(|root| root.focus())
                            .is_some_and(|widget| {
                                widget.is::<gtk::Editable>()
                                    || widget.is::<gtk::TextView>()
                                    || widget.is::<gtk::Text>()
                            });

                        if !editing_text {
                            imp.copy_selected_messages();
                            return glib::Propagation::Stop;
                        }
                    }

                    glib::Propagation::Proceed
                }
            ));
            self.obj().add_controller(controller);
        }

        /// Whether any messages are currently selected.
        pub(super) fn is_selection_mode(&self) -> bool {
            !self.selected_events.borrow().is_empty()
        }

        /// Whether the given event identifier is currently selected.
        pub(super) fn is_event_selected(&self, id: &TimelineEventItemId) -> bool {
            self.selected_events.borrow().contains(id)
        }

        /// Toggle selection of the given event identifier.
        pub(super) fn toggle_event_selection(&self, id: &TimelineEventItemId) {
            let mut selected = self.selected_events.borrow_mut();
            if !selected.remove(id) {
                selected.insert(id.clone());
                self.selection_anchor.replace(Some(id.clone()));
            } else if selected.is_empty() {
                self.selection_anchor.replace(None);
            }
            drop(selected);

            self.update_selection_ui();
        }

        /// Select a contiguous range of events from the anchor event to
        /// `target_id`.
        pub(super) fn select_event_range(&self, target_id: &TimelineEventItemId) {
            let Some(anchor_id) = self.selection_anchor.borrow().clone() else {
                self.toggle_event_selection(target_id);
                return;
            };
            let Some(timeline) = self.timeline.obj() else {
                self.toggle_event_selection(target_id);
                return;
            };

            let items = timeline.items();
            let mut anchor_idx = None;
            let mut target_idx = None;

            for i in 0..items.n_items() {
                let Some(event) = items.item(i).and_downcast::<Event>() else {
                    continue;
                };
                let id = event.identifier();
                if id == anchor_id {
                    anchor_idx = Some(i);
                }
                if id == *target_id {
                    target_idx = Some(i);
                }
            }

            let (Some(start), Some(end)) = (anchor_idx, target_idx) else {
                self.toggle_event_selection(target_id);
                return;
            };

            let (low, high) = if start <= end {
                (start, end)
            } else {
                (end, start)
            };

            let mut selected = self.selected_events.borrow_mut();
            for i in low..=high {
                if let Some(event) = items.item(i).and_downcast::<Event>()
                    && event.is_message_like()
                {
                    selected.insert(event.identifier());
                }
            }
            drop(selected);

            self.selection_anchor.replace(Some(target_id.clone()));
            self.update_selection_ui();
        }

        /// Clear the current multi-message selection.
        #[template_callback]
        fn clear_selection(&self) {
            if self.selected_events.borrow().is_empty() {
                return;
            }
            self.selected_events.borrow_mut().clear();
            self.selection_anchor.replace(None);
            self.update_selection_ui();
        }

        /// Update the selection bar and notify listeners of selection changes.
        fn update_selection_ui(&self) {
            let count = self.selected_events.borrow().len();
            let active = count > 0;
            self.selection_revealer.set_reveal_child(active);

            if active {
                self.selection_label.set_label(&ngettext_f(
                    "{n} selected",
                    "{n} selected",
                    count as u32,
                    &[("n", &count.to_string())],
                ));
            }

            self.obj().emit_by_name::<()>("selection-changed", &[]);
        }

        /// Copy all selected messages in chronological order to the clipboard.
        #[template_callback]
        fn copy_selected_messages(&self) {
            let selected = self.selected_events.borrow().clone();
            if selected.is_empty() {
                return;
            }
            let Some(timeline) = self.timeline.obj() else {
                return;
            };

            let items = timeline.items();
            let mut lines = Vec::new();
            for i in 0..items.n_items() {
                let Some(event) = items.item(i).and_downcast::<Event>() else {
                    continue;
                };
                if !selected.contains(&event.identifier()) {
                    continue;
                }
                if let Some(formatted) = format_event_for_copy(&event) {
                    lines.push(formatted);
                }
            }

            if lines.is_empty() {
                return;
            }

            let obj = self.obj();
            obj.clipboard().set_text(&lines.join("\n"));
            toast!(obj, gettext("Messages copied to clipboard"));
            self.clear_selection();
        }
    }
}

/// Format an [`Event`] for multi-message clipboard copy.
fn format_event_for_copy(event: &Event) -> Option<String> {
    let body = event_searchable_text(event).or_else(|| {
        let message = event.message()?;
        match message.msgtype() {
            MessageType::Image(_) => Some(gettext("[Image]")),
            MessageType::Video(_) => Some(gettext("[Video]")),
            MessageType::Audio(_) => Some(gettext("[Audio]")),
            MessageType::File(_) => Some(gettext("[File]")),
            MessageType::Location(_) => Some(gettext("[Location]")),
            _ => None,
        }
    })?;

    let time = event
        .timestamp()
        .format("%H:%M")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let sender = event.sender().display_name();

    Some(format!("[{time}] {sender}: {body}"))
}

/// Extract searchable plaintext from a timeline [`Event`].
fn event_searchable_text(event: &Event) -> Option<String> {
    let message = event.message()?;
    match message.msgtype() {
        MessageType::Text(m) => Some(m.body.clone()),
        MessageType::Emote(m) => Some(format!("{} {}", event.sender().display_name(), m.body)),
        MessageType::Notice(m) => Some(m.body.clone()),
        MessageType::ServerNotice(m) => Some(m.body.clone()),
        _ => event
            .media_message()
            .and_then(|media| media.caption().map(|(caption, _)| caption)),
    }
}

glib::wrapper! {
    /// A view that displays the timeline of a room and ways to send new messages.
    pub struct RoomHistory(ObjectSubclass<imp::RoomHistory>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl RoomHistory {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// The header bar of the room history.
    pub(crate) fn header_bar(&self) -> &adw::HeaderBar {
        &self.imp().header_bar
    }

    /// The message toolbar of the room history.
    pub(super) fn message_toolbar(&self) -> &MessageToolbar {
        &self.imp().message_toolbar
    }

    /// Enable or disable the mode allowing the room history to stick to the
    /// bottom based on scrollbar position.
    pub(crate) fn enable_sticky_mode(&self, enable: bool) {
        let imp = self.imp();
        if enable {
            imp.set_sticky(imp.is_at_bottom());
        } else {
            imp.set_sticky(false);
        }
    }

    /// Handle a paste action.
    pub(crate) fn handle_paste_action(&self) {
        self.imp().message_toolbar.handle_paste_action();
    }

    /// The context menu for rows presenting an [`Event`].
    fn event_context_menu(&self) -> &EventActionsContextMenu {
        self.imp().event_context_menu()
    }

    /// Whether multi-message selection mode is currently active.
    pub(super) fn is_selection_mode(&self) -> bool {
        self.imp().is_selection_mode()
    }

    /// Whether the given event identifier is currently selected.
    pub(super) fn is_event_selected(&self, id: &TimelineEventItemId) -> bool {
        self.imp().is_event_selected(id)
    }

    /// Toggle selection of the given event identifier.
    pub(super) fn toggle_event_selection(&self, id: &TimelineEventItemId) {
        self.imp().toggle_event_selection(id);
    }

    /// Whether the given event is currently highlighted.
    pub(super) fn is_event_highlighted(&self, event: &Event) -> bool {
        self.imp().is_event_highlighted(event)
    }

    /// Select a contiguous range of events from the anchor event to
    /// `target_id`.
    pub(super) fn select_event_range(&self, target_id: &TimelineEventItemId) {
        self.imp().select_event_range(target_id);
    }
}

/// Set the proper child of the given `GtkListItem` for the given
/// [`VirtualItem`].
///
/// Constructs or reuses the child widget as necessary.
fn set_virtual_item_child(list_item: &gtk::ListItem, virtual_item: &VirtualItem) {
    let kind = &virtual_item.kind();

    match kind {
        VirtualItemKind::Spinner => {
            if !list_item
                .child()
                .is_some_and(|widget| widget.is::<adw::Spinner>())
            {
                let spinner = adw::Spinner::builder()
                    .margin_top(12)
                    .margin_bottom(12)
                    .height_request(24)
                    .width_request(24)
                    .build();
                spinner.add_css_class("room-history-row");
                spinner.set_accessible_role(gtk::AccessibleRole::ListItem);
                list_item.set_child(Some(&spinner));
            }
        }
        VirtualItemKind::Typing => {
            let child = list_item.child_or_default::<TypingRow>();
            let typing_list = virtual_item.room().typing_list();
            child.set_list(Some(typing_list));
        }
        VirtualItemKind::TimelineStart
        | VirtualItemKind::DayDivider(_)
        | VirtualItemKind::NewMessages => {
            let divider = list_item.child_or_default::<DividerRow>();
            divider.set_virtual_item(Some(virtual_item));
        }
    }
}
