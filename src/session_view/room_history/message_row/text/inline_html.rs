//! Helpers for making Pango-compatible strings from inline HTML.

use std::fmt::Write;

use gettextrs::gettext;
use gtk::pango;
use ruma::html::{
    Children, NodeData, NodeRef,
    matrix::{AnchorUri, MatrixElement, SpanData},
};
use tracing::debug;

use crate::{
    components::Pill,
    gettext_f,
    prelude::*,
    session::Room,
    utils::string::{Linkifier, PangoStrMutExt},
};

/// URI prefix used for interactive inline spoiler links in Pango markup.
pub(super) const SPOILER_URI_PREFIX: &str = "practal-spoiler:";

/// A segment produced by [`InlineHtmlBuilder`].
#[derive(Debug)]
pub(super) enum InlineSegment {
    /// Pango markup text (may include `\u{FFFC}` placeholders for pills).
    Markup(String),
    /// A mention pill corresponding to a `\u{FFFC}` placeholder.
    Pill(Pill),
    /// An interactive inline spoiler (`<span data-mx-spoiler>`).
    Spoiler {
        /// Optional spoiler reason from `data-mx-spoiler="reason"`.
        reason: Option<String>,
        /// The inner segments of the spoiler.
        segments: Vec<InlineSegment>,
    },
}

/// Output of [`InlineHtmlBuilder`].
#[derive(Debug)]
pub(super) enum InlineBuildOutput {
    /// Normal inline text with optional mention pills and no spoilers.
    Plain {
        markup: String,
        pills: Option<Vec<Pill>>,
    },
    /// Rich inline content containing one or more interactive spoilers.
    WithSpoilers {
        segments: Vec<InlineSegment>,
        spoiler_count: usize,
        has_pills: bool,
    },
}

/// Helper type to construct a Pango-compatible string from inline HTML nodes.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct InlineHtmlBuilder<'a> {
    /// Whether this string should be on a single line.
    single_line: bool,
    /// Whether to append an ellipsis at the end of the string.
    ellipsis: bool,
    /// Whether whitespace should be preserved.
    preserve_whitespace: bool,
    /// The mentions detection setting.
    mentions: MentionsMode<'a>,
    /// Collected segments when one or more spoilers are encountered.
    segments: Vec<InlineSegment>,
    /// Number of spoilers encountered.
    spoiler_count: usize,
    /// Whether any mention pill was encountered (inside or outside spoilers).
    has_pills: bool,
    /// Mention pills accumulated in the current markup buffer.
    pills: Vec<Pill>,
    /// The current Pango markup buffer.
    inner: String,
    /// Whether this string was truncated because at the first newline.
    truncated: bool,
    /// Whether to account for `truncated` when appending children.
    ignore_truncated: bool,
}

impl<'a> InlineHtmlBuilder<'a> {
    /// Constructs a new inline HTML string builder for the given room.
    ///
    /// If `single_line` is set to `true`, the string will be ellipsized at the
    /// first line break.
    ///
    /// If `ellipsis` is set to `true`, an ellipsis will be added at the end of
    /// the string.
    ///
    /// If `preserve_whitespace` is set to `true`, all whitespace will be
    /// preserved, otherwise it will be collapsed according to the HTML spec.
    pub(super) fn new(single_line: bool, ellipsis: bool, preserve_whitespace: bool) -> Self {
        Self {
            single_line,
            ellipsis,
            preserve_whitespace,
            mentions: MentionsMode::default(),
            segments: Vec::new(),
            spoiler_count: 0,
            has_pills: false,
            pills: Vec::new(),
            inner: String::new(),
            truncated: false,
            ignore_truncated: false,
        }
    }

    /// Enable mentions detection in the given room.
    ///
    /// If `detect_at_room` is `true`, it will also try to detect `@room`
    /// mentions.
    pub(super) fn detect_mentions(mut self, room: &'a Room, detect_at_room: bool) -> Self {
        self.mentions = MentionsMode::WithMentions {
            room,
            detect_at_room,
        };
        self
    }

    /// Append and consume the given sender name for an emote, if it is set.
    pub(super) fn append_emote_with_name(mut self, name: &mut Option<&str>) -> Self {
        self.inner.maybe_append_emote_name(name);
        self
    }

    /// Flush the current `inner` buffer and `pills` into `self.segments`.
    fn flush_to_segments(&mut self) {
        if !self.inner.is_empty() {
            let text = std::mem::take(&mut self.inner);
            let mut pills = std::mem::take(&mut self.pills).into_iter();
            let mut parts = text.split('\u{FFFC}');
            if let Some(first) = parts.next()
                && !first.is_empty()
            {
                self.segments.push(InlineSegment::Markup(first.to_owned()));
            }
            for part in parts {
                if let Some(pill) = pills.next() {
                    self.segments.push(InlineSegment::Pill(pill));
                }
                if !part.is_empty() {
                    self.segments.push(InlineSegment::Markup(part.to_owned()));
                }
            }
        }
    }

    /// Export the Pango-compatible string and the [`Pill`]s that were
    /// constructed, if any (for callers that do not need spoilers).
    pub(super) fn build(self) -> (String, Option<Vec<Pill>>) {
        match self.build_output() {
            InlineBuildOutput::Plain { markup, pills } => (markup, pills),
            InlineBuildOutput::WithSpoilers {
                segments,
                spoiler_count,
                ..
            } => {
                let (markup, pills) =
                    render_inline_segments(&segments, &vec![false; spoiler_count], false);
                (markup, (!pills.is_empty()).then_some(pills))
            }
        }
    }

    /// Export structured inline output, preserving interactive spoilers if
    /// present.
    pub(super) fn build_output(mut self) -> InlineBuildOutput {
        let is_empty = self.segments.is_empty() && self.inner.is_empty();
        let ellipsis = (self.ellipsis && !is_empty) | self.truncated;

        if ellipsis {
            self.inner.append_ellipsis();
        } else if !self.preserve_whitespace && !self.inner.is_empty() {
            self.inner.truncate_end_whitespaces();
        }

        if self.spoiler_count == 0 {
            let pills = (!self.pills.is_empty()).then_some(self.pills);
            return InlineBuildOutput::Plain {
                markup: self.inner,
                pills,
            };
        }

        self.flush_to_segments();

        InlineBuildOutput::WithSpoilers {
            segments: self.segments,
            spoiler_count: self.spoiler_count,
            has_pills: self.has_pills,
        }
    }

    /// Construct the string with the given inline nodes by converting them to
    /// Pango markup.
    ///
    /// Returns the Pango-compatible string and the [`Pill`]s that were
    /// constructed, if any.
    #[cfg(test)]
    pub(super) fn build_with_nodes(
        mut self,
        nodes: impl IntoIterator<Item = NodeRef>,
    ) -> (String, Option<Vec<Pill>>) {
        self.append_nodes(nodes, true);
        self.build()
    }

    /// Construct structured inline output with the given inline nodes.
    pub(super) fn build_output_with_nodes(
        mut self,
        nodes: impl IntoIterator<Item = NodeRef>,
    ) -> InlineBuildOutput {
        self.append_nodes(nodes, true);
        self.build_output()
    }

    /// Construct the string by traversing the nodes an returning only the text
    /// it contains.
    ///
    /// Node that markup contained in the text is not escaped and newlines are
    /// not removed.
    pub(super) fn build_with_nodes_text(
        mut self,
        nodes: impl IntoIterator<Item = NodeRef>,
    ) -> String {
        self.append_nodes_text(nodes);

        let (inner, _) = self.build();
        inner
    }

    /// Append the given inline node by converting it to Pango markup.
    fn append_node(&mut self, node: &NodeRef, context: NodeContext) {
        match node.data() {
            NodeData::Element(data) => {
                let data = data.to_matrix();
                self.append_element_node(node, data.element, context.should_linkify);
            }
            NodeData::Text(text) => {
                self.append_text_node(text.borrow().as_ref(), context);
            }
            data => {
                debug!("Unexpected HTML node: {data:?}");
            }
        }
    }

    /// Append the given inline element node by converting it to Pango markup.
    fn append_element_node(
        &mut self,
        node: &NodeRef,
        element: MatrixElement,
        should_linkify: bool,
    ) {
        match element {
            MatrixElement::Del | MatrixElement::S => {
                self.append_tags_and_children("s", node.children(), should_linkify);
            }
            MatrixElement::A(anchor) => {
                // First, check if it's a mention, if we detect mentions.
                if let Some(uri) = &anchor.href
                    && let MentionsMode::WithMentions { room, .. } = self.mentions
                    && let Some(pill) = self.inner.maybe_append_mention(uri, room)
                {
                    self.has_pills = true;
                    self.pills.push(pill);

                    return;
                }

                // It's not a mention, render the link, if it has a URI.
                let mut has_opening_tag = false;

                if let Some(uri) = &anchor.href {
                    has_opening_tag = self.append_link_opening_tag_from_anchor_uri(uri);
                }

                // Always render the children.
                self.ignore_truncated = true;

                // Don't try to linkify text if we render the element, it does
                // not make sense to nest links.
                let should_linkify = !has_opening_tag && should_linkify;

                self.append_nodes(node.children(), should_linkify);

                self.ignore_truncated = false;

                if has_opening_tag {
                    self.inner.push_str("</a>");
                }
            }
            MatrixElement::Sup => {
                self.append_tags_and_children("sup", node.children(), should_linkify);
            }
            MatrixElement::Sub => {
                self.append_tags_and_children("sub", node.children(), should_linkify);
            }
            MatrixElement::B | MatrixElement::Strong => {
                self.append_tags_and_children("b", node.children(), should_linkify);
            }
            MatrixElement::I | MatrixElement::Em => {
                self.append_tags_and_children("i", node.children(), should_linkify);
            }
            MatrixElement::U => {
                self.append_tags_and_children("u", node.children(), should_linkify);
            }
            MatrixElement::Code(_) => {
                // Don't try to linkify text, it does not make sense to detect
                // links inside code.
                self.append_tags_and_children("tt", node.children(), false);
            }
            MatrixElement::Br => {
                if self.single_line {
                    self.truncated = true;
                } else {
                    if !self.preserve_whitespace {
                        // Remove whitespaces before the newline.
                        self.inner.truncate_end_whitespaces();
                    }

                    self.inner.push('\n');
                }
            }
            MatrixElement::Span(span) => {
                self.append_span(&span, node.children(), should_linkify);
            }
            element => {
                debug!("Unexpected HTML inline element: {element:?}");
                self.append_nodes(node.children(), should_linkify);
            }
        }
    }

    /// Append the given text node content.
    fn append_text_node(&mut self, text: &str, context: NodeContext) {
        // Collapse whitespaces and remove them at the beginning and end of an
        // HTML element, and after a newline.
        let text = if self.preserve_whitespace {
            text.to_owned()
        } else {
            text.collapse_whitespaces(
                context.is_first_child || self.inner.ends_with('\n'),
                context.is_last_child,
            )
        };

        if context.should_linkify {
            if let MentionsMode::WithMentions {
                room,
                detect_at_room,
            } = self.mentions
            {
                let before = self.pills.len();
                Linkifier::new(&mut self.inner)
                    .detect_mentions(room, &mut self.pills, detect_at_room)
                    .linkify(&text);
                if self.pills.len() > before {
                    self.has_pills = true;
                }
            } else {
                Linkifier::new(&mut self.inner).linkify(&text);
            }
        } else {
            self.inner.push_str(&text.escape_markup());
        }
    }

    /// Append the given inline nodes, converted to Pango markup.
    fn append_nodes(&mut self, nodes: impl IntoIterator<Item = NodeRef>, should_linkify: bool) {
        let mut is_first_child = true;
        let mut nodes_iter = nodes.into_iter().peekable();

        while let Some(node) = nodes_iter.next() {
            let child_context = NodeContext {
                should_linkify,
                is_first_child,
                is_last_child: nodes_iter.peek().is_none(),
            };

            self.append_node(&node, child_context);

            if self.truncated && !self.ignore_truncated {
                // Stop as soon as the string is truncated.
                break;
            }

            is_first_child = false;
        }
    }

    /// Append the given inline children, converted to Pango markup, surrounded
    /// by tags with the given name.
    fn append_tags_and_children(
        &mut self,
        tag_name: &str,
        children: Children,
        should_linkify: bool,
    ) {
        let _ = write!(self.inner, "<{tag_name}>");

        self.append_nodes(children, should_linkify);

        let _ = write!(self.inner, "</{tag_name}>");
    }

    /// Append the opening Pango markup link tag of the given anchor URI.
    ///
    /// The URI is also used as a title, so users can preview the link on hover.
    ///
    /// Returns `true` if the opening tag was successfully constructed.
    fn append_link_opening_tag_from_anchor_uri(&mut self, uri: &AnchorUri) -> bool {
        match uri {
            AnchorUri::Matrix(uri) => {
                self.inner.append_link_opening_tag(uri.to_string());
                true
            }
            AnchorUri::MatrixTo(uri) => {
                self.inner.append_link_opening_tag(uri.to_string());
                true
            }
            AnchorUri::Other(uri) => {
                if crate::utils::is_allowed_external_uri(uri) {
                    self.inner.append_link_opening_tag(uri);
                    true
                } else {
                    debug!("Blocked anchor URI with disallowed scheme: {uri}");
                    false
                }
            }
            uri => {
                debug!("Unsupported anchor URI format: {uri:?}");
                false
            }
        }
    }

    /// Append the span with the given data and inline children as Pango Markup.
    ///
    /// Whether we are an inside an anchor or not decides if we try to linkify
    /// the text contained in the children nodes.
    fn append_span(&mut self, span: &SpanData, children: Children, should_linkify: bool) {
        if let Some(spoiler_reason) = &span.spoiler {
            let reason = spoiler_reason.trim();
            let reason = (!reason.is_empty()).then(|| reason.to_owned());

            if self.single_line {
                let placeholder = if let Some(reason) = reason {
                    gettext_f(
                        // Translators: Do NOT translate the content between '{' and '}',
                        // this is a variable name.
                        "[Spoiler: {reason}]",
                        &[("reason", &reason)],
                    )
                } else {
                    gettext("[Spoiler]")
                };
                let _ = write!(self.inner, "<i>{}</i>", placeholder.escape_markup());
                return;
            }

            let mut child_builder = InlineHtmlBuilder::new(false, false, self.preserve_whitespace);
            if let MentionsMode::WithMentions {
                room,
                detect_at_room,
            } = self.mentions
            {
                child_builder = child_builder.detect_mentions(room, detect_at_room);
            }

            let bg_color = span.bg_color.as_deref().filter(|c| is_valid_pango_color(c));
            let color = span.color.as_deref().filter(|c| is_valid_pango_color(c));

            if bg_color.is_some() || color.is_some() {
                child_builder.inner.push_str("<span");
                if let Some(bg_color) = bg_color {
                    let _ = write!(
                        child_builder.inner,
                        r#" bgcolor="{}""#,
                        bg_color.escape_markup()
                    );
                }
                if let Some(color) = color {
                    let _ = write!(child_builder.inner, r#" color="{}""#, color.escape_markup());
                }
                child_builder.inner.push('>');
                child_builder.append_nodes(children, should_linkify);
                child_builder.inner.push_str("</span>");
            } else {
                child_builder.append_nodes(children, should_linkify);
            }

            child_builder.flush_to_segments();
            if !child_builder.segments.is_empty() {
                self.flush_to_segments();
                self.has_pills |= child_builder.has_pills;
                self.spoiler_count += 1 + child_builder.spoiler_count;
                self.segments.push(InlineSegment::Spoiler {
                    reason,
                    segments: child_builder.segments,
                });
            }
            return;
        }

        let bg_color = span.bg_color.as_deref().filter(|c| is_valid_pango_color(c));
        let color = span.color.as_deref().filter(|c| is_valid_pango_color(c));

        if bg_color.is_none() && color.is_none() {
            self.append_nodes(children, should_linkify);
            return;
        }

        self.inner.push_str("<span");

        if let Some(bg_color) = bg_color {
            let _ = write!(self.inner, r#" bgcolor="{}""#, bg_color.escape_markup());
        }
        if let Some(color) = color {
            let _ = write!(self.inner, r#" color="{}""#, color.escape_markup());
        }

        self.inner.push('>');

        self.append_nodes(children, should_linkify);

        self.inner.push_str("</span>");
    }

    /// Append the text contained in the nodes to the string.
    ///
    /// Returns `true` if the text was ellipsized.
    fn append_nodes_text(&mut self, nodes: impl IntoIterator<Item = NodeRef>) {
        for node in nodes {
            match node.data() {
                NodeData::Text(t) => {
                    let borrowed_t = t.borrow();
                    let t = borrowed_t.as_ref();

                    if self.single_line
                        && let Some(newline_pos) = t.find('\n')
                    {
                        self.truncated = true;

                        self.inner.push_str(&t[..newline_pos]);
                        self.inner.append_ellipsis();

                        break;
                    }

                    self.inner.push_str(t);
                }
                NodeData::Element(data) => {
                    if data.name.local.as_ref() == "br" {
                        if self.single_line {
                            self.truncated = true;
                            break;
                        }

                        self.inner.push('\n');
                    } else {
                        self.append_nodes_text(node.children());
                    }
                }
                _ => {}
            }

            if self.truncated {
                // Stop as soon as the string is truncated.
                break;
            }
        }
    }
}

/// The mentions mode of the [`InlineHtmlBuilder`].
#[derive(Debug, Default, Clone, Copy)]
enum MentionsMode<'a> {
    /// The builder will not detect mentions.
    #[default]
    NoMentions,
    /// The builder will detect mentions.
    WithMentions {
        /// The room containing the mentions.
        room: &'a Room,
        /// Whether to detect `@room` mentions.
        detect_at_room: bool,
    },
}

/// Context for an HTML node.
#[derive(Debug, Clone, Copy)]
struct NodeContext {
    /// Whether we should try to search for links in the text of the node.
    should_linkify: bool,
    /// Whether this is the first child node of an element.
    is_first_child: bool,
    /// Whether this is the last child node of an element.
    is_last_child: bool,
}

/// Render [`InlineSegment`]s into Pango markup and active [`Pill`]s according
/// to which spoilers are currently revealed.
pub(super) fn render_inline_segments(
    segments: &[InlineSegment],
    revealed: &[bool],
    is_dark: bool,
) -> (String, Vec<Pill>) {
    let mut markup = String::new();
    let mut pills = Vec::new();
    let mut spoiler_idx = 0;

    render_segments_inner(
        segments,
        revealed,
        is_dark,
        &mut spoiler_idx,
        &mut markup,
        &mut pills,
    );

    (markup, pills)
}

fn render_segments_inner(
    segments: &[InlineSegment],
    revealed: &[bool],
    is_dark: bool,
    spoiler_idx: &mut usize,
    out: &mut String,
    pills: &mut Vec<Pill>,
) {
    let (hidden_fg, hidden_bg, revealed_fg, revealed_bg) = if is_dark {
        ("#ebebeb", "#525252", "#ffffff", "#ffffff1c")
    } else {
        ("#2e2e2e", "#d4d4d4", "#1e1e1e", "#00000014")
    };

    for segment in segments {
        match segment {
            InlineSegment::Markup(s) => out.push_str(s),
            InlineSegment::Pill(pill) => {
                out.push('\u{FFFC}');
                pills.push(pill.clone());
            }
            InlineSegment::Spoiler { reason, segments } => {
                let idx = *spoiler_idx;
                *spoiler_idx += 1;

                let is_revealed = revealed.get(idx).copied().unwrap_or(false);
                if !is_revealed {
                    // Advance spoiler_idx past any nested spoilers inside this
                    // hidden spoiler so indices stay stable.
                    *spoiler_idx += count_nested_spoilers(segments);

                    let label = if let Some(reason) = reason {
                        gettext_f(
                            // Translators: Do NOT translate the content between '{' and '}',
                            // this is a variable name.
                            "Spoiler: {reason}",
                            &[("reason", reason)],
                        )
                    } else {
                        gettext("Spoiler")
                    };
                    let _ = write!(
                        out,
                        r#"<a href="{SPOILER_URI_PREFIX}{idx}"><span underline="none" color="{hidden_fg}" bgcolor="{hidden_bg}"> {} </span></a>"#,
                        label.escape_markup(),
                    );
                } else {
                    let mut inner_markup = String::new();
                    let mut inner_pills = Vec::new();
                    render_segments_inner(
                        segments,
                        revealed,
                        is_dark,
                        spoiler_idx,
                        &mut inner_markup,
                        &mut inner_pills,
                    );
                    pills.extend(inner_pills);

                    if inner_markup.contains("<a ") {
                        // Pango does not allow nested `<a>` tags, so keep inner
                        // links clickable and append a compact `[Hide]` toggle.
                        let hide = gettext("Hide");
                        let _ = write!(
                            out,
                            r#"<span bgcolor="{revealed_bg}">{inner_markup}</span> <a href="{SPOILER_URI_PREFIX}{idx}"><span underline="none" size="small" alpha="65%">[{}]</span></a>"#,
                            hide.escape_markup(),
                        );
                    } else {
                        let _ = write!(
                            out,
                            r#"<a href="{SPOILER_URI_PREFIX}{idx}"><span underline="none" color="{revealed_fg}" bgcolor="{revealed_bg}">{inner_markup}</span></a>"#,
                        );
                    }
                }
            }
        }
    }
}

fn count_nested_spoilers(segments: &[InlineSegment]) -> usize {
    segments
        .iter()
        .map(|seg| match seg {
            InlineSegment::Spoiler { segments, .. } => 1 + count_nested_spoilers(segments),
            _ => 0,
        })
        .sum()
}

/// Whether the given string is a valid color accepted by Pango markup.
fn is_valid_pango_color(color: &str) -> bool {
    !color.contains('\0') && pango::Color::parse_with_alpha(color).is_ok()
}
