use adw::{prelude::*, subclass::prelude::*};
use gettextrs::gettext;
use gtk::{glib, glib::clone};
use ruma::{
    UInt,
    events::poll::{
        start::PollKind,
        unstable_start::{
            NewUnstablePollStartEventContent, UnstablePollAnswer, UnstablePollAnswers,
            UnstablePollStartContentBlock, UnstablePollStartEventContent,
        },
    },
};
use tracing::error;

use crate::{gettext_f, session::Room, spawn, spawn_tokio, toast};

/// Minimum number of answers required by MSC3381.
const MIN_POLL_ANSWERS: usize = 2;
/// Maximum number of answers allowed by MSC3381.
const MAX_POLL_ANSWERS: usize = 20;

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use super::*;

    #[derive(Debug, Default, glib::Properties)]
    #[properties(wrapper_type = super::CreatePollDialog)]
    pub struct CreatePollDialog {
        /// The room where the poll will be sent.
        #[property(get, set, construct_only)]
        room: OnceCell<Room>,
        question_entry: OnceCell<adw::EntryRow>,
        kind_row: OnceCell<adw::ComboRow>,
        max_selections_row: OnceCell<adw::SpinRow>,
        options_group: OnceCell<adw::PreferencesGroup>,
        add_option_button: OnceCell<gtk::Button>,
        create_button: OnceCell<gtk::Button>,
        option_rows: RefCell<Vec<adw::EntryRow>>,
        is_sending: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CreatePollDialog {
        const NAME: &'static str = "CreatePollDialog";
        type Type = super::CreatePollDialog;
        type ParentType = adw::Dialog;
    }

    #[glib::derived_properties]
    impl ObjectImpl for CreatePollDialog {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_title(&gettext("Create Poll"));
            obj.set_content_width(440);
            obj.set_content_height(540);

            let toolbar_view = adw::ToolbarView::new();

            let header = adw::HeaderBar::builder()
                .show_start_title_buttons(false)
                .show_end_title_buttons(false)
                .build();

            let cancel_button = gtk::Button::builder().label(gettext("Cancel")).build();
            cancel_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.close();
                }
            ));
            header.pack_start(&cancel_button);

            let create_button = gtk::Button::builder()
                .label(gettext("Create"))
                .sensitive(false)
                .css_classes(["suggested-action"])
                .build();
            create_button.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    spawn!(async move {
                        imp.send_poll().await;
                    });
                }
            ));
            header.pack_end(&create_button);
            self.create_button.set(create_button).unwrap();

            toolbar_view.add_top_bar(&header);

            let page = adw::PreferencesPage::new();

            // Question & settings group.
            let details_group = adw::PreferencesGroup::builder()
                .title(gettext("Question"))
                .build();

            let question_entry = adw::EntryRow::builder()
                .title(gettext("Ask a question…"))
                .build();
            question_entry.connect_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.update_state();
                }
            ));
            details_group.add(&question_entry);
            self.question_entry.set(question_entry).unwrap();

            let kind_model = gtk::StringList::new(&[
                &gettext("Open poll (results visible)"),
                &gettext("Closed poll (results hidden until ended)"),
            ]);
            let kind_row = adw::ComboRow::builder()
                .title(gettext("Poll Type"))
                .model(&kind_model)
                .selected(0)
                .build();
            details_group.add(&kind_row);
            self.kind_row.set(kind_row).unwrap();

            let adjustment = gtk::Adjustment::new(1.0, 1.0, 2.0, 1.0, 1.0, 0.0);
            let max_selections_row = adw::SpinRow::builder()
                .title(gettext("Maximum Selections"))
                .adjustment(&adjustment)
                .build();
            details_group.add(&max_selections_row);
            self.max_selections_row.set(max_selections_row).unwrap();

            page.add(&details_group);

            // Answer options group.
            let options_group = adw::PreferencesGroup::builder()
                .title(gettext("Options"))
                .build();

            let add_option_button = gtk::Button::builder()
                .css_classes(["flat"])
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("add-symbolic")
                        .label(gettext("Add Option"))
                        .build(),
                )
                .build();
            add_option_button.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.add_option_row();
                }
            ));
            options_group.set_header_suffix(Some(&add_option_button));
            self.add_option_button.set(add_option_button).unwrap();

            page.add(&options_group);
            self.options_group.set(options_group).unwrap();

            // Start with two empty options.
            self.add_option_row();
            self.add_option_row();

            toolbar_view.set_content(Some(&page));
            obj.set_child(Some(&toolbar_view));
        }
    }

    impl WidgetImpl for CreatePollDialog {}
    impl AdwDialogImpl for CreatePollDialog {}

    impl CreatePollDialog {
        /// Add a new option entry row to the options group.
        fn add_option_row(&self) {
            if self.option_rows.borrow().len() >= MAX_POLL_ANSWERS {
                return;
            }

            let idx = self.option_rows.borrow().len() + 1;
            let row = adw::EntryRow::builder()
                .title(gettext_f(
                    // Translators: Do NOT translate the content between '{' and '}',
                    // this is a variable name.
                    "Option {n}",
                    &[("n", &idx.to_string())],
                ))
                .build();

            let remove_btn = gtk::Button::builder()
                .icon_name("remove-symbolic")
                .valign(gtk::Align::Center)
                .tooltip_text(gettext("Remove Option"))
                .css_classes(["flat", "circular"])
                .build();
            remove_btn.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                #[weak]
                row,
                move |_| {
                    imp.remove_option_row(&row);
                }
            ));
            row.add_suffix(&remove_btn);
            row.connect_changed(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    imp.update_state();
                }
            ));

            self.options_group.get().unwrap().add(&row);
            self.option_rows.borrow_mut().push(row);
            self.refresh_option_rows();
            self.update_state();
        }

        /// Remove an option entry row if more than the minimum remain.
        fn remove_option_row(&self, row: &adw::EntryRow) {
            if self.option_rows.borrow().len() <= MIN_POLL_ANSWERS {
                return;
            }

            self.options_group.get().unwrap().remove(row);
            self.option_rows.borrow_mut().retain(|r| r != row);
            self.refresh_option_rows();
            self.update_state();
        }

        /// Renumber option rows and update remove/add button states.
        fn refresh_option_rows(&self) {
            let rows = self.option_rows.borrow();
            let count = rows.len();

            for (i, row) in rows.iter().enumerate() {
                row.set_title(&gettext_f(
                    // Translators: Do NOT translate the content between '{' and '}',
                    // this is a variable name.
                    "Option {n}",
                    &[("n", &(i + 1).to_string())],
                ));
            }

            if let Some(add_btn) = self.add_option_button.get() {
                add_btn.set_sensitive(count < MAX_POLL_ANSWERS);
            }

            if let Some(spin) = self.max_selections_row.get() {
                let adj = spin.adjustment();
                let upper = (count as f64).max(1.0);
                adj.set_upper(upper);
                if adj.value() > upper {
                    adj.set_value(upper);
                }
            }
        }

        /// Update whether the Create button is sensitive.
        fn update_state(&self) {
            if self.is_sending.get() {
                self.create_button.get().unwrap().set_sensitive(false);
                return;
            }

            let has_question = !self.question_entry.get().unwrap().text().trim().is_empty();
            let non_empty_options = self
                .option_rows
                .borrow()
                .iter()
                .filter(|r| !r.text().trim().is_empty())
                .count();

            self.create_button
                .get()
                .unwrap()
                .set_sensitive(has_question && non_empty_options >= MIN_POLL_ANSWERS);
        }

        /// Send the poll start event to the room.
        async fn send_poll(&self) {
            if self.is_sending.get() {
                return;
            }

            let question = self.question_entry.get().unwrap().text().trim().to_owned();
            let option_texts: Vec<String> = self
                .option_rows
                .borrow()
                .iter()
                .map(|r| r.text().trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect();

            if question.is_empty() || option_texts.len() < MIN_POLL_ANSWERS {
                return;
            }

            let answers_vec: Vec<UnstablePollAnswer> = option_texts
                .iter()
                .map(|text| UnstablePollAnswer::new(glib::uuid_string_random().to_string(), text))
                .collect();

            let Ok(answers) = UnstablePollAnswers::try_from(answers_vec) else {
                return;
            };

            let kind = if self.kind_row.get().unwrap().selected() == 1 {
                PollKind::Undisclosed
            } else {
                PollKind::Disclosed
            };

            let max_sel = (self.max_selections_row.get().unwrap().value() as u64)
                .clamp(1, option_texts.len() as u64);

            let mut block = UnstablePollStartContentBlock::new(question.clone(), answers);
            block.kind = kind;
            block.max_selections = UInt::try_from(max_sel).unwrap_or_else(|_| UInt::from(1u8));

            let mut fallback_lines = Vec::with_capacity(option_texts.len() + 1);
            fallback_lines.push(question);
            for (i, option) in option_texts.iter().enumerate() {
                fallback_lines.push(format!("{}. {option}", i + 1));
            }
            let fallback_text = fallback_lines.join("\n");

            let content = UnstablePollStartEventContent::New(
                NewUnstablePollStartEventContent::plain_text(fallback_text, block),
            );

            self.is_sending.set(true);
            self.update_state();

            let matrix_room = self.room.get().unwrap().matrix_room().clone();
            let handle = spawn_tokio!(async move { matrix_room.send(content).await });

            match handle.await.expect("task was not aborted") {
                Ok(_) => {
                    self.obj().close();
                }
                Err(error) => {
                    error!("Could not send poll: {error}");
                    self.is_sending.set(false);
                    self.update_state();
                    toast!(self.obj(), gettext("Could not create poll"));
                }
            }
        }
    }
}

glib::wrapper! {
    /// A dialog for creating an MSC3381 Matrix poll.
    pub struct CreatePollDialog(ObjectSubclass<imp::CreatePollDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl CreatePollDialog {
    pub fn new(room: &Room) -> Self {
        glib::Object::builder().property("room", room).build()
    }
}
