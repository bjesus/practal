use adw::{prelude::*, subclass::prelude::*};
use gettextrs::{gettext, ngettext};
use gtk::{glib, glib::clone, pango};
use matrix_sdk_ui::timeline::PollState;
use ruma::{
    OwnedEventId, UserId,
    events::poll::{
        start::PollKind, unstable_end::UnstablePollEndEventContent,
        unstable_response::UnstablePollResponseEventContent,
    },
};
use tracing::error;

use super::ContentFormat;
use crate::{gettext_f, ngettext_f, prelude::*, session::Room, spawn, spawn_tokio, toast};

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct MessagePoll {}

    #[glib::object_subclass]
    impl ObjectSubclass for MessagePoll {
        const NAME: &'static str = "ContentMessagePoll";
        type Type = super::MessagePoll;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("message-poll");
        }
    }

    impl ObjectImpl for MessagePoll {}
    impl WidgetImpl for MessagePoll {}
    impl BinImpl for MessagePoll {}
}

glib::wrapper! {
    /// A widget displaying an MSC3381 Matrix poll in the timeline.
    pub struct MessagePoll(ObjectSubclass<imp::MessagePoll>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessagePoll {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Update this widget to present the given [`PollState`].
    #[allow(clippy::too_many_lines)]
    pub(crate) fn update(
        &self,
        poll_state: &PollState,
        format: ContentFormat,
        room: &Room,
        event_id: Option<&OwnedEventId>,
        sender_id: &UserId,
    ) {
        let results = poll_state.results();

        if format != ContentFormat::Natural {
            let row = gtk::Box::builder()
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();
            let icon = gtk::Image::builder()
                .icon_name("view-list-symbolic")
                .css_classes(["dimmed"])
                .build();
            let label = gtk::Label::builder()
                .label(gettext_f(
                    // Translators: Do NOT translate the content between '{' and '}',
                    // this is a variable name.
                    "Poll: {question}",
                    &[("question", &results.question)],
                ))
                .ellipsize(pango::EllipsizeMode::End)
                .xalign(0.0)
                .build();
            row.append(&icon);
            row.append(&label);
            self.set_child(Some(&row));
            return;
        }

        let is_ended = results.end_time.is_some();
        let show_results = is_ended || matches!(results.kind, PollKind::Disclosed);
        let own_user_id = room.own_member().user_id().to_owned();
        let max_selections = results.max_selections.max(1);

        let my_selections: Vec<String> = results
            .answers
            .iter()
            .filter(|answer| {
                results
                    .votes
                    .get(&answer.id)
                    .is_some_and(|voters| voters.contains(&own_user_id))
            })
            .map(|answer| answer.id.clone())
            .collect();

        let total_votes: usize = results.votes.values().map(Vec::len).sum();
        let winning_count: usize = results
            .answers
            .iter()
            .map(|a| results.votes.get(&a.id).map_or(0, Vec::len))
            .max()
            .unwrap_or(0);

        let can_vote = !is_ended
            && event_id.is_some()
            && room.is_joined()
            && room.permissions().can_send_message();

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["poll-card"])
            .build();

        // Header: icon + question + optional "Ended" pill.
        let header = gtk::Box::builder()
            .spacing(8)
            .valign(gtk::Align::Start)
            .build();
        let icon = gtk::Image::builder()
            .icon_name("view-list-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["poll-icon"])
            .build();
        let question_label = gtk::Label::builder()
            .label(&results.question)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .selectable(true)
            .css_classes(["poll-question"])
            .build();
        header.append(&icon);
        header.append(&question_label);

        if is_ended {
            let ended_badge = gtk::Label::builder()
                .label(gettext("Ended"))
                .valign(gtk::Align::Center)
                .css_classes(["poll-ended-badge", "caption"])
                .build();
            header.append(&ended_badge);
        }
        card.append(&header);

        // Answer options.
        let options_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();

        for answer in &results.answers {
            let vote_count = results.votes.get(&answer.id).map_or(0, Vec::len);
            let is_selected = my_selections.contains(&answer.id);
            let is_winner = is_ended && winning_count > 0 && vote_count == winning_count;

            let mut css_classes = vec!["poll-option"];
            if is_selected {
                css_classes.push("selected");
            }
            if is_winner {
                css_classes.push("winner");
            }

            let option_btn = gtk::Button::builder()
                .css_classes(css_classes)
                .sensitive(can_vote)
                .build();

            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();

            let top_row = gtk::Box::builder()
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();

            let indicator = gtk::Box::builder()
                .valign(gtk::Align::Center)
                .halign(gtk::Align::Center)
                .css_classes(if max_selections > 1 {
                    vec!["poll-indicator", "poll-indicator-multi"]
                } else {
                    vec!["poll-indicator"]
                })
                .build();
            if is_selected {
                let check = gtk::Image::builder()
                    .icon_name("checkmark-symbolic")
                    .pixel_size(12)
                    .build();
                indicator.append(&check);
            }
            top_row.append(&indicator);

            let answer_label = gtk::Label::builder()
                .label(&answer.text)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .xalign(0.0)
                .hexpand(true)
                .build();
            top_row.append(&answer_label);

            if show_results {
                let percent = if total_votes > 0 {
                    ((vote_count as f64 / total_votes as f64) * 100.0).round() as u32
                } else {
                    0
                };
                let stats_label = gtk::Label::builder()
                    .label(format!("{vote_count} ({percent}%)"))
                    .valign(gtk::Align::Center)
                    .css_classes(["dimmed", "numeric", "caption"])
                    .build();
                top_row.append(&stats_label);
            }

            inner.append(&top_row);

            if show_results {
                let fraction = if total_votes > 0 {
                    vote_count as f64 / total_votes as f64
                } else {
                    0.0
                };
                let bar = gtk::ProgressBar::builder()
                    .fraction(fraction)
                    .css_classes(["poll-progress"])
                    .build();
                inner.append(&bar);
            }

            option_btn.set_child(Some(&inner));

            if can_vote && let Some(poll_event_id) = event_id.cloned() {
                let answer_id = answer.id.clone();
                let current_selections = my_selections.clone();
                let room = room.clone();
                option_btn.connect_clicked(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |btn| {
                        let next_selections = if max_selections <= 1 {
                            if current_selections.contains(&answer_id) {
                                Vec::new()
                            } else {
                                vec![answer_id.clone()]
                            }
                        } else {
                            let mut next = current_selections.clone();
                            if let Some(pos) = next.iter().position(|id| id == &answer_id) {
                                next.remove(pos);
                            } else if (next.len() as u64) < max_selections {
                                next.push(answer_id.clone());
                            } else {
                                toast!(
                                    obj,
                                    ngettext_f(
                                        // Translators: Do NOT translate the content between '{'
                                        // and '}', this is
                                        // a variable name.
                                        "You can select at most {n} option",
                                        "You can select at most {n} options",
                                        max_selections as u32,
                                        &[("n", &max_selections.to_string())],
                                    )
                                );
                                return;
                            }
                            next
                        };

                        btn.set_sensitive(false);
                        let matrix_room = room.matrix_room().clone();
                        let poll_event_id = poll_event_id.clone();
                        spawn!(clone!(
                            #[weak]
                            obj,
                            #[weak]
                            btn,
                            async move {
                                let content = UnstablePollResponseEventContent::new(
                                    next_selections,
                                    poll_event_id,
                                );
                                let handle =
                                    spawn_tokio!(async move { matrix_room.send(content).await });
                                if let Err(error) = handle.await.expect("task was not aborted") {
                                    error!("Could not send poll response: {error}");
                                    btn.set_sensitive(true);
                                    toast!(obj, gettext("Could not submit vote"));
                                }
                            }
                        ));
                    }
                ));
            }

            options_box.append(&option_btn);
        }

        card.append(&options_box);

        // Footer: vote count / status + optional "End Poll" button.
        let footer = gtk::Box::builder()
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        let votes_text = ngettext_f(
            // Translators: Do NOT translate the content between '{' and '}',
            // this is a variable name.
            "{n} vote",
            "{n} votes",
            total_votes as u32,
            &[("n", &total_votes.to_string())],
        );

        let footer_text = if is_ended {
            gettext_f(
                // Translators: Do NOT translate the content between '{' and '}',
                // this is a variable name.
                "Final results · {votes}",
                &[("votes", &votes_text)],
            )
        } else if !show_results {
            if my_selections.is_empty() {
                gettext("Results hidden until poll ends")
            } else {
                gettext("Vote recorded · Results hidden until poll ends")
            }
        } else if max_selections > 1 {
            let max_text = ngettext(
                "Up to 1 selection",
                &gettext_f(
                    // Translators: Do NOT translate the content between '{' and '}',
                    // this is a variable name.
                    "Up to {n} selections",
                    &[("n", &max_selections.to_string())],
                ),
                max_selections as u32,
            );
            format!("{votes_text} · {max_text}")
        } else {
            votes_text
        };

        let footer_label = gtk::Label::builder()
            .label(&footer_text)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .css_classes(["dimmed", "caption"])
            .build();
        footer.append(&footer_label);

        let can_end = !is_ended
            && event_id.is_some()
            && room.is_joined()
            && (sender_id == own_user_id || room.permissions().can_redact_other());

        if can_end && let Some(poll_event_id) = event_id.cloned() {
            let end_btn = gtk::Button::builder()
                .label(gettext("End Poll"))
                .css_classes(["flat", "caption"])
                .valign(gtk::Align::Center)
                .build();

            let summary = build_poll_end_summary(&results);
            let room = room.clone();
            end_btn.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    let dialog = adw::AlertDialog::builder()
                        .heading(gettext("End Poll?"))
                        .body(gettext(
                            "People will no longer be able to vote and the final results will be shown.",
                        ))
                        .default_response("cancel")
                        .close_response("cancel")
                        .build();
                    dialog.add_responses(&[
                        ("cancel", &gettext("Cancel")),
                        ("end", &gettext("End Poll")),
                    ]);
                    dialog.set_response_appearance("end", adw::ResponseAppearance::Destructive);

                    let room = room.clone();
                    let poll_event_id = poll_event_id.clone();
                    let summary = summary.clone();
                    spawn!(clone!(
                        #[weak]
                        obj,
                        async move {
                            let response = dialog.choose_future(Some(&obj)).await;
                            if response != "end" {
                                return;
                            }
                            let matrix_room = room.matrix_room().clone();
                            let content =
                                UnstablePollEndEventContent::new(summary, poll_event_id);
                            let handle =
                                spawn_tokio!(async move { matrix_room.send(content).await });
                            if let Err(error) = handle.await.expect("task was not aborted") {
                                error!("Could not end poll: {error}");
                                toast!(obj, gettext("Could not end poll"));
                            }
                        }
                    ));
                }
            ));
            footer.append(&end_btn);
        }

        card.append(&footer);
        self.set_child(Some(&card));
    }
}

impl Default for MessagePoll {
    fn default() -> Self {
        Self::new()
    }
}

/// Build a plain-text summary of the final poll results for clients that do not
/// support MSC3381 polls.
fn build_poll_end_summary(results: &matrix_sdk_ui::timeline::PollResult) -> String {
    let mut lines = Vec::with_capacity(results.answers.len() + 1);
    lines.push(gettext_f(
        // Translators: Do NOT translate the content between '{' and '}',
        // this is a variable name.
        "Poll ended: {question}",
        &[("question", &results.question)],
    ));

    for answer in &results.answers {
        let count = results.votes.get(&answer.id).map_or(0, Vec::len);
        lines.push(format!("- {} ({count})", answer.text));
    }

    lines.join("\n")
}
