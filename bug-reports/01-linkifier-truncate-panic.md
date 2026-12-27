# Zero-Click Crash in Linkifier on Plain-Text Messages and Room Topics

## 1. How to trigger it

Send a plain-text Matrix message (`m.room.message` with `msgtype: "m.text"`, `"m.notice"`, `"m.emote"`, or a media caption) containing:

```text
!a€&:example.com
```

(or `@a€&:example.com`, or `#a€&:example.com`).

When any Fractal user views the room, the client panics immediately with no interaction required:

```text
assertion failed: self.is_char_boundary(new_len)
```

Because the same linkifier is also used for room topics and room descriptions (`RemoteRoom::set_topic`, `Room::update_topic`, invite views, and public room previews), putting `!a€&:example.com` in a room's topic also crashes the client when the room is viewed or previewed.

## 2. What causes it (in simple language)

When turning plain text into Pango markup, Fractal reads the text piece by piece and immediately writes each piece into an output string while escaping special characters (for example, `&` is expanded from 1 byte to 5 bytes as `&amp;`).

When it sees a domain name like `example.com`, it looks back at the previous piece of text to see if it was actually the start of a Matrix ID (like `!a€&:`). If it was, Fractal tries to erase that prefix from the output string by shortening the output string by the **original (unescaped)** byte length of the prefix:

- Original prefix `!a€&:` is **7 bytes**.
- Escaped prefix already written to the output (`!a€&amp;:`) is **11 bytes**.
- Shortening 11 bytes by 7 bytes cuts the string at byte **4**, which lands right in the middle of the 3-byte UTF-8 character `€` (bytes 2..5).

In Rust, cutting a `String` in the middle of a multi-byte UTF-8 character causes an immediate panic (`String::truncate`), which aborts the app.

A related problem also happens if `@room:` precedes a domain (e.g. `@room:example.com`) in a message with `@room` mention detection enabled: `@room` (5 bytes) has already been replaced with the 8-byte `<widget>` placeholder, so subtracting the original 6-byte length slices `<widget>:` down to `<wi`—producing invalid markup and leaving a stray mention pill behind.

## 3. Suggested patch

Instead of appending a plain-text span immediately and later trying to `truncate()` it back out, keep the previous non-URL span pending until we check whether the next URL span combines with its suffix. This removes all `String::truncate` calls from `Linkifier`.

```diff
diff --git a/src/utils/string/mod.rs b/src/utils/string/mod.rs
index 91d07d18..0c1b8611 100644
--- a/src/utils/string/mod.rs
+++ b/src/utils/string/mod.rs
@@ -286,50 +286,64 @@ impl<'a> Linkifier<'a> {
         // Allow URLS without a scheme.
         finder.url_must_have_scheme(false);
 
-        let mut prev_span = None;
+        let mut pending_span = None;
 
         for span in finder.spans(text) {
             let span_text = span.as_str();
 
             match span.kind() {
                 Some(LinkKind::Url) => {
-                    let is_valid_url = self.append_detected_url(span_text, prev_span);
-
-                    if is_valid_url {
-                        prev_span = None;
-                    } else {
-                        prev_span = Some(span_text);
-                    }
+                    pending_span = self.append_detected_url(span_text, pending_span.take());
                 }
                 Some(LinkKind::Email) => {
+                    if let Some(prev_span) = pending_span.take() {
+                        self.append_pending_span(prev_span);
+                    }
+
                     self.inner
                         .append_link_opening_tag(format!("{EMAIL_URI_PREFIX}{span_text}"));
                     self.inner.push_str(&span_text.escape_markup());
                     self.inner.push_str("</a>");
-
-                    // The span was a valid email so we will not need to check it for the next span.
-                    prev_span = None;
                 }
                 _ => {
-                    if let MentionsMode::WithMentions {
-                        pills,
-                        room,
-                        detect_at_room: true,
-                    } = &mut self.mentions
-                    {
-                        if let Some(pill) = self.inner.append_and_replace_at_room(span_text, room) {
-                            pills.push(pill);
-                        }
-
-                        prev_span = Some(span_text);
-                        continue;
+                    if let Some(prev_span) = pending_span.take() {
+                        self.append_pending_span(prev_span);
                     }
 
-                    self.append_string(span_text);
-                    prev_span = Some(span_text);
+                    pending_span = Some(PendingSpan {
+                        text: span_text,
+                        detect_at_room: true,
+                    });
                 }
             }
         }
+
+        if let Some(prev_span) = pending_span {
+            self.append_pending_span(prev_span);
+        }
+    }
+
+    /// Append a pending non-URL span to the result.
+    fn append_pending_span(&mut self, span: PendingSpan<'_>) {
+        if span.text.is_empty() {
+            return;
+        }
+
+        if span.detect_at_room
+            && let MentionsMode::WithMentions {
+                pills,
+                room,
+                detect_at_room: true,
+            } = &mut self.mentions
+        {
+            if let Some(pill) = self.inner.append_and_replace_at_room(span.text, room) {
+                pills.push(pill);
+            }
+
+            return;
+        }
+
+        self.append_string(span.text);
     }
 
     /// Append the given string.
@@ -356,15 +370,20 @@ impl<'a> Linkifier<'a> {
 
     /// Append the given string detected as a URL.
     ///
-    /// Appends false positives as normal strings, otherwise appends it as a
-    /// URI.
-    ///
-    /// Returns `true` if it was detected as a valid URL.
-    fn append_detected_url(&mut self, detected_url: &str, prev_span: Option<&str>) -> bool {
+    /// Appends false positives as normal strings (returned as a pending span
+    /// for the next iteration), otherwise appends it as a URI.
+    fn append_detected_url<'b>(
+        &mut self,
+        detected_url: &'b str,
+        prev_span: Option<PendingSpan<'b>>,
+    ) -> Option<PendingSpan<'b>> {
         if Url::parse(detected_url).is_ok() {
             // This is a full URL with a scheme, we can trust that it is valid.
+            if let Some(prev_span) = prev_span {
+                self.append_pending_span(prev_span);
+            }
             self.append_uri(detected_url, detected_url);
-            return true;
+            return None;
         }
 
         // It does not have a scheme, try to split it to get only the domain.
@@ -385,8 +404,13 @@ impl<'a> Linkifier<'a> {
         // Check that the top-level domain is known.
         if !domain.rsplit_once('.').is_some_and(|(_, d)| tld::exist(d)) {
             // This is a false positive, treat it like a regular string.
-            self.append_string(detected_url);
-            return false;
+            if let Some(prev_span) = prev_span {
+                self.append_pending_span(prev_span);
+            }
+            return Some(PendingSpan {
+                text: detected_url,
+                detect_at_room: false,
+            });
         }
 
         // The LinkFinder detects the homeserver part of `matrix:` URIs and Matrix
@@ -396,37 +420,38 @@ impl<'a> Linkifier<'a> {
 
         // First, detect if the previous character is `:`, this is common to URIs and
         // identifiers.
-        if let Some(prev_span) = prev_span.filter(|s| s.ends_with(':')) {
-            // Most identifiers in Matrix do not have a list of allowed characters, so all
-            // characters are allowed… which makes it difficult to find where they start.
-            // We have to set arbitrary rules for the localpart to match most cases:
-            // - No whitespaces
-            // - No `:`, as it is the separator between localpart and server name, and after
-            //   the scheme in URIs
-            // - As soon as we encounter a known sigil, we assume we have the full ID. We
-            //   ignore event IDs because we need a room to be able to generate a link.
-            if let Some((pos, c)) = prev_span[..]
-                .char_indices()
-                .rev()
-                // Skip the `:` we detected earlier.
-                .skip(1)
-                .find(|(_, c)| c.is_whitespace() || matches!(c, ':' | '!' | '#' | '@'))
+        if let Some(prev_span) = prev_span {
+            if prev_span.text.ends_with(':')
+                // Most identifiers in Matrix do not have a list of allowed characters, so all
+                // characters are allowed… which makes it difficult to find where they start.
+                // We have to set arbitrary rules for the localpart to match most cases:
+                // - No whitespaces
+                // - No `:`, as it is the separator between localpart and server name, and after
+                //   the scheme in URIs
+                // - As soon as we encounter a known sigil, we assume we have the full ID. We
+                //   ignore event IDs because we need a room to be able to generate a link.
+                && let Some((pos, c)) = prev_span.text
+                    .char_indices()
+                    .rev()
+                    // Skip the `:` we detected earlier.
+                    .skip(1)
+                    .find(|(_, c)| c.is_whitespace() || matches!(c, ':' | '!' | '#' | '@'))
             {
-                let maybe_id_start = &prev_span[pos..];
+                let maybe_id_start = &prev_span.text[pos..];
 
                 match c {
-                    ':' if prev_span[..pos].ends_with(MATRIX_URI_SCHEME) => {
+                    ':' if prev_span.text[..pos].ends_with(MATRIX_URI_SCHEME) => {
                         // This should be a matrix URI.
                         let maybe_full_uri =
                             format!("{MATRIX_URI_SCHEME}{maybe_id_start}{detected_url}");
                         if MatrixUri::parse(&maybe_full_uri).is_ok() {
-                            // Remove the start of the URI from the string.
-                            self.inner.truncate(
-                                self.inner.len() - maybe_id_start.len() - MATRIX_URI_SCHEME.len(),
-                            );
+                            self.append_pending_span(PendingSpan {
+                                text: &prev_span.text[..pos - MATRIX_URI_SCHEME.len()],
+                                ..prev_span
+                            });
                             self.append_uri(&maybe_full_uri, &maybe_full_uri);
 
-                            return true;
+                            return None;
                         }
                     }
                     '!' => {
@@ -434,11 +459,13 @@ impl<'a> Linkifier<'a> {
                         if let Ok(room_id) =
                             RoomId::parse(format!("{maybe_id_start}{detected_url}"))
                         {
-                            // Remove the start of the ID from the string.
-                            self.inner.truncate(self.inner.len() - maybe_id_start.len());
+                            self.append_pending_span(PendingSpan {
+                                text: &prev_span.text[..pos],
+                                ..prev_span
+                            });
                             // Transform it into a link.
                             self.append_uri(&room_id.matrix_to_uri().to_string(), room_id.as_str());
-                            return true;
+                            return None;
                         }
                     }
                     '#' => {
@@ -446,14 +473,16 @@ impl<'a> Linkifier<'a> {
                         if let Ok(room_alias) =
                             RoomAliasId::parse(format!("{maybe_id_start}{detected_url}"))
                         {
-                            // Remove the start of the ID from the string.
-                            self.inner.truncate(self.inner.len() - maybe_id_start.len());
+                            self.append_pending_span(PendingSpan {
+                                text: &prev_span.text[..pos],
+                                ..prev_span
+                            });
                             // Transform it into a link.
                             self.append_uri(
                                 &room_alias.matrix_to_uri().to_string(),
                                 room_alias.as_str(),
                             );
-                            return true;
+                            return None;
                         }
                     }
                     '@' => {
@@ -461,11 +490,13 @@ impl<'a> Linkifier<'a> {
                         if let Ok(user_id) =
                             UserId::parse(format!("{maybe_id_start}{detected_url}"))
                         {
-                            // Remove the start of the ID from the string.
-                            self.inner.truncate(self.inner.len() - maybe_id_start.len());
+                            self.append_pending_span(PendingSpan {
+                                text: &prev_span.text[..pos],
+                                ..prev_span
+                            });
                             // Transform it into a link.
                             self.append_uri(&user_id.matrix_to_uri().to_string(), user_id.as_str());
-                            return true;
+                            return None;
                         }
                     }
                     _ => {
@@ -474,13 +505,25 @@ impl<'a> Linkifier<'a> {
                     }
                 }
             }
+
+            self.append_pending_span(prev_span);
         }
 
         self.append_uri(&format!("{HTTPS_URI_PREFIX}{detected_url}"), detected_url);
-        true
+        None
     }
 }
 
+/// A non-URL span waiting to be appended to the [`Linkifier`]'s output once we
+/// know the following span does not combine with its suffix.
+#[derive(Debug, Clone, Copy)]
+struct PendingSpan<'a> {
+    /// The raw unescaped text of the span.
+    text: &'a str,
+    /// Whether `@room` mentions should be detected in this span.
+    detect_at_room: bool,
+}
+
 /// The mentions mode of the [`Linkifier`].
 #[derive(Debug, Default)]
 enum MentionsMode<'a> {
diff --git a/src/utils/string/tests.rs b/src/utils/string/tests.rs
index f0fb719a..2becbef6 100644
--- a/src/utils/string/tests.rs
+++ b/src/utils/string/tests.rs
@@ -99,3 +99,35 @@ fn linkify_text() {
         r#"My homeserver for matrix: <a href="https://gnome.org" title="https://gnome.org">gnome.org</a>"#
     );
 }
+
+#[test]
+fn linkify_escaped_multibyte_matrix_ids() {
+    // Regression tests for UTF-8 boundary panics when markup-escaped characters
+    // expand in the previous span before a detected domain.
+    assert_eq!(
+        linkify("!a€&:example.com"),
+        r#"<a href="https://matrix.to/#/!a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/!a%E2%82%AC&amp;amp;:example.com">!a€&amp;:example.com</a>"#
+    );
+    assert_eq!(
+        linkify("@a€&:example.com"),
+        r#"<a href="https://matrix.to/#/@a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/@a%E2%82%AC&amp;amp;:example.com">@a€&amp;:example.com</a>"#
+    );
+    assert_eq!(
+        linkify("#a€&:example.com"),
+        r#"<a href="https://matrix.to/#/%23a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/%23a%E2%82%AC&amp;amp;:example.com">#a€&amp;:example.com</a>"#
+    );
+    assert_eq!(
+        linkify("prefix & !a€&:example.com"),
+        r#"prefix &amp; <a href="https://matrix.to/#/!a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/!a%E2%82%AC&amp;amp;:example.com">!a€&amp;:example.com</a>"#
+    );
+    assert_eq!(
+        linkify("prefix < > \" ' @a€&:example.com suffix"),
+        r#"prefix &lt; &gt; &quot; &apos; <a href="https://matrix.to/#/@a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/@a%E2%82%AC&amp;amp;:example.com">@a€&amp;:example.com</a> suffix"#
+    );
+    assert_eq!(
+        linkify("matrix:r/a€&:example.com"),
+        r#"<a href="matrix:r/a€&amp;:example.com" title="matrix:r/a€&amp;amp;:example.com">matrix:r/a€&amp;:example.com</a>"#
+    );
+    assert_eq!(
+        linkify("matrix:roomid/a€&:example.com"),
+        r#"<a href="matrix:roomid/a€&amp;:example.com" title="matrix:roomid/a€&amp;amp;:example.com">matrix:roomid/a€&amp;:example.com</a>"#
+    );
+}
```
