## How to trigger it

Send an HTML message (`msgtype: "m.text"`, `format: "org.matrix.custom.html"`) with this `formatted_body`:

```html
<span data-mx-color="red&quot;&gt;&lt;span font_scale=&quot;4&quot;&gt;x&lt;/span&gt;&lt;/span&gt;&lt;span color=&quot;red">hi</span>
```

When a Fractal user opens the room, GTK/Pango aborts the process immediately:

```text
Pango:ERROR:../pango/itemize.c:1170:collect_font_scale: code should not be reached
Bail out!
```

The same trick can also inject clickable links with URI schemes the HTML sanitizer normally blocks (like `file://` or `smb://`):

```html
<span data-mx-color="red&quot;&gt;&lt;a href=&quot;file:///etc/passwd&quot;&gt;click&lt;/a&gt;&lt;/span&gt;&lt;span color=&quot;red">hi</span>
```

Or put a stray `&` in the attribute (`<span data-mx-color="&amp;">hi</span>`), which breaks markup parsing and makes the message render blank.

## What's the issue

In `InlineHtmlBuilder::append_span` (`src/session_view/room_history/message_row/text/inline_html.rs`), Fractal copies `data-mx-color` and `data-mx-bg-color` directly into Pango's `<span color="..." bgcolor="...">` tag without checking or escaping the values.

Because the HTML sanitizer passes those attributes through as raw text, an attacker can include quotes and angle brackets in the color value to close the `<span>` tag early and inject any Pango markup they want:
- Injecting `<span font_scale="4">` triggers an assertion failure in Pango and crashes Fractal with no click needed.
- Injecting `<a href="...">` bypasses the HTML sanitizer's URI scheme filter and creates a clickable link opened by GTK's default handler.
- Any invalid color value or unescaped `&` causes Pango to reject the whole markup string, leaving the message blank.

## Suggested fix

I know the project doesn't accept LLM contributions, but if you're interested I've fixed it on my fork by validating colors with `pango::Color::parse_with_alpha` and escaping them: https://github.com/bjesus/practal/commit/f3acc0212b57b6e2e63c0ab09317529356b38a15
