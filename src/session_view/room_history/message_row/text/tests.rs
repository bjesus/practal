use ruma::html::Html;

use super::inline_html::InlineHtmlBuilder;

#[test]
fn text_with_no_markup() {
    let html = Html::parse("A simple text");
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(s, "A simple text");
    assert!(pills.is_none());
}

#[test]
fn single_line() {
    let html = Html::parse("A simple text<br>on several lines");
    let (s, pills) = InlineHtmlBuilder::new(true, false, false).build_with_nodes(html.children());

    assert_eq!(s, "A simple text…");
    assert!(pills.is_none());

    let html = Html::parse("\nThis is a paragraph<br />\n\nThis is another paragraph\n");
    let (s, pills) = InlineHtmlBuilder::new(true, false, false).build_with_nodes(html.children());

    assert_eq!(s, "This is a paragraph…");
    assert!(pills.is_none());
}

#[test]
fn add_ellipsis() {
    let html = Html::parse("A simple text");
    let (s, pills) = InlineHtmlBuilder::new(false, true, false).build_with_nodes(html.children());

    assert_eq!(s, "A simple text…");
    assert!(pills.is_none());
}

#[test]
fn no_duplicate_ellipsis() {
    let html = Html::parse("A simple text...<br>...on several lines");
    let (s, pills) = InlineHtmlBuilder::new(true, false, false).build_with_nodes(html.children());

    assert_eq!(s, "A simple text...");
    assert!(pills.is_none());
}

#[test]
fn trim_end_spaces() {
    let html = Html::parse("A high-altitude text 🗻   ");
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(s, "A high-altitude text 🗻");
    assert!(pills.is_none());
}

#[test]
fn collapse_whitespace() {
    let original = "Hello \nyou! \nYou are <b>my \nfriend</b>.";
    let html = Html::parse(original);

    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, "Hello you! You are <b>my friend</b>.");
    assert!(pills.is_none());

    let (s, pills) = InlineHtmlBuilder::new(false, false, true).build_with_nodes(html.children());
    assert_eq!(s, original);
    assert!(pills.is_none());

    let original = " Hello    \nyou! \n\nYou are \n<b>   my \nfriend   </b>.  ";
    let html = Html::parse(original);

    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, "Hello you! You are <b>my friend</b>.");
    assert!(pills.is_none());

    let (s, pills) = InlineHtmlBuilder::new(false, false, true).build_with_nodes(html.children());
    assert_eq!(s, original);
    assert!(pills.is_none());
}

#[test]
fn sanitize_inline_html() {
    let html = Html::parse(
        r#"A <strong>text</strong> with <a href="https://docs.local/markup"><i>markup</i></a>"#,
    );
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(
        s,
        r#"A <b>text</b> with <a href="https://docs.local/markup" title="https://docs.local/markup"><i>markup</i></a>"#
    );
    assert!(pills.is_none());
}

#[test]
fn escape_markup() {
    let html = Html::parse(
        r#"Go to <a href="https://docs.local?this=this&that=that">this &amp; that docs</a>"#,
    );
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(
        s,
        r#"Go to <a href="https://docs.local?this=this&amp;that=that" title="https://docs.local?this=this&amp;amp;that=that">this &amp; that docs</a>"#
    );
    assert!(pills.is_none());
}

#[test]
fn linkify() {
    let html = Html::parse(
        "The homepage is https://gnome.org, and you can contact me at contact@me.local",
    );
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(
        s,
        r#"The homepage is <a href="https://gnome.org" title="https://gnome.org">https://gnome.org</a>, and you can contact me at <a href="mailto:contact@me.local" title="mailto:contact@me.local">contact@me.local</a>"#
    );
    assert!(pills.is_none());
}

#[test]
fn do_not_linkify_inside_anchor() {
    let html = Html::parse(r#"The homepage is <a href="https://gnome.org">https://gnome.org</a>"#);
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(
        s,
        r#"The homepage is <a href="https://gnome.org" title="https://gnome.org">https://gnome.org</a>"#
    );
    assert!(pills.is_none());
}

#[test]
fn do_not_linkify_inside_code() {
    let html = Html::parse("The homepage is <code>https://gnome.org</code>");
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());

    assert_eq!(s, "The homepage is <tt>https://gnome.org</tt>");
    assert!(pills.is_none());
}

#[test]
fn emote_name() {
    let html = Html::parse("sent a beautiful picture.");
    let (s, pills) = InlineHtmlBuilder::new(false, false, false)
        .append_emote_with_name(&mut Some("Jun"))
        .build_with_nodes(html.children());

    assert_eq!(s, "<b>Jun</b> sent a beautiful picture.");
    assert!(pills.is_none());
}

#[test]
fn span_colors_valid_and_malicious() {
    // Valid colors are preserved and produce valid Pango markup.
    let html = Html::parse(r##"<span data-mx-color="red" data-mx-bg-color="#00ff0080">hi</span>"##);
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, r##"<span bgcolor="#00ff0080" color="red">hi</span>"##);
    assert!(pills.is_none());
    assert!(gtk::pango::parse_markup(&s, '\0').is_ok());

    // Markup injection crash PoC must be rejected cleanly without breaking
    // rendering.
    let html = Html::parse(
        r#"<span data-mx-color="red&quot;&gt;&lt;span font_scale=&quot;4&quot;&gt;x&lt;/span&gt;&lt;/span&gt;&lt;span color=&quot;red">hi</span>"#,
    );
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, "hi");
    assert!(pills.is_none());
    assert!(gtk::pango::parse_markup(&s, '\0').is_ok());

    // Arbitrary link injection PoC in data-mx-bg-color must also be rejected.
    let html = Html::parse(
        r#"<span data-mx-bg-color="red&quot;&gt;&lt;a href=&quot;file:///etc/passwd&quot;&gt;click&lt;/a&gt;&lt;/span&gt;&lt;span bgcolor=&quot;red">hi</span>"#,
    );
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, "hi");
    assert!(pills.is_none());
    assert!(gtk::pango::parse_markup(&s, '\0').is_ok());

    // Malformed color value such as `&` must not break markup parsing.
    let html = Html::parse(r#"<span data-mx-color="&amp;">hi</span>"#);
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, "hi");
    assert!(pills.is_none());
    assert!(gtk::pango::parse_markup(&s, '\0').is_ok());

    // Mixed valid and invalid color attributes keep only the valid one.
    let html =
        Html::parse(r##"<span data-mx-color="#112233" data-mx-bg-color="not-a-color">hi</span>"##);
    let (s, pills) = InlineHtmlBuilder::new(false, false, false).build_with_nodes(html.children());
    assert_eq!(s, r##"<span color="#112233">hi</span>"##);
    assert!(pills.is_none());
    assert!(gtk::pango::parse_markup(&s, '\0').is_ok());
}

/// Whether the markup is valid once `<a>` tags are removed.
///
/// `GtkLabel` handles links itself before passing the markup to Pango, whose
/// parser does not know the `<a>` tag.
fn is_valid_label_markup(markup: &str) -> bool {
    let mut stripped = String::new();
    let mut rest = markup.replace("</a>", "");
    while let Some(start) = rest.find("<a ") {
        stripped.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            return false;
        };
        rest = rest[start + end + 1..].to_owned();
    }
    stripped.push_str(&rest);

    gtk::pango::parse_markup(&stripped, '\0').is_ok()
}

#[test]
fn inline_spoilers() {
    use super::inline_html::{InlineBuildOutput, render_inline_segments};

    // Normal mode produces structured spoiler segments that render as valid
    // inline Pango markup in both hidden and revealed states.
    let html = Html::parse(r#"Hello <span data-mx-spoiler>secret <b>text</b></span>!"#);
    let output =
        InlineHtmlBuilder::new(false, false, false).build_output_with_nodes(html.children());
    let InlineBuildOutput::WithSpoilers {
        segments,
        spoiler_count,
        ..
    } = output
    else {
        panic!("expected spoiler output");
    };
    assert_eq!(spoiler_count, 1);

    let (hidden, _) = render_inline_segments(&segments, &[false], false);
    assert!(hidden.contains("practal-spoiler:0"));
    assert!(!hidden.contains("secret"));
    assert!(is_valid_label_markup(&hidden));

    let (revealed, _) = render_inline_segments(&segments, &[true], false);
    assert!(revealed.contains("secret <b>text</b>"));
    assert!(is_valid_label_markup(&revealed));

    // Reason attribute and special characters produce valid Pango markup.
    let html = Html::parse(r#"<span data-mx-spoiler="Star Wars">Luke's father</span>"#);
    let InlineBuildOutput::WithSpoilers { segments, .. } =
        InlineHtmlBuilder::new(false, false, false).build_output_with_nodes(html.children())
    else {
        panic!("expected spoiler output");
    };
    let (hidden, _) = render_inline_segments(&segments, &[false], true);
    assert!(hidden.contains("Star Wars"));
    assert!(!hidden.contains("Luke"));
    assert!(is_valid_label_markup(&hidden));

    let (revealed, _) = render_inline_segments(&segments, &[true], true);
    assert!(revealed.contains("Luke&apos;s father"));
    assert!(is_valid_label_markup(&revealed));

    // Links inside spoilers avoid nested <a> tags in Pango markup.
    let html = Html::parse(r#"<span data-mx-spoiler>See https://gnome.org now</span>"#);
    let InlineBuildOutput::WithSpoilers { segments, .. } =
        InlineHtmlBuilder::new(false, false, false).build_output_with_nodes(html.children())
    else {
        panic!("expected spoiler output");
    };
    let (revealed, _) = render_inline_segments(&segments, &[true], false);
    assert!(revealed.contains("https://gnome.org"));
    assert!(is_valid_label_markup(&revealed));

    // Single-line / compact mode never leaks spoiler text.
    let html = Html::parse(r#"Check <span data-mx-spoiler="Movie">ending</span> out"#);
    let (s, pills) = InlineHtmlBuilder::new(true, false, false).build_with_nodes(html.children());
    assert!(!s.contains("ending"));
    assert!(s.contains("Movie"));
    assert!(pills.is_none());
}
