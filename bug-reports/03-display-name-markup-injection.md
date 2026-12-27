## How to trigger it

Set a Matrix user's display name to:

```xml
<span font_scale="4">x</span>
```

Then either:
- **Start typing** in a room shared with a Fractal user. The typing indicator turns into `<b><span font_scale="4">x</span></b> is typing…`, and GTK/Pango aborts the process immediately (`collect_font_scale: code should not be reached`).
- **Send an in-room verification request** to a Fractal user. The verification banner automatically renders `<b>{display_name}</b> wants to be verified` with the same effect, and the same pattern is used across all the identity verification pages.

You can also set a display name like `<a href="file:///etc/passwd">click</a>` to render a clickable link inside the typing indicator or verification UI, or include a stray `&` to break markup parsing.

## What's the issue

Several `GtkLabel` widgets enable Pango markup so they can display names in bold (`<b>{name}</b>`), but they insert the raw Matrix display name directly into the markup string without escaping it:

- `TypingRow::update_label` (`src/session_view/room_history/typing_row.rs`)
- `VerificationInfoBar::update_bar` (`src/session_view/room_history/verification_info_bar.rs`)
- All 10 pages in `src/identity_verification_view/` (`accept_request_page.rs`, `cancelled_page.rs`, `choose_method_page.rs`, `completed_page.rs`, `confirm_qr_code_page.rs`, `no_supported_methods_page.rs`, `qr_code_scanned_page.rs`, `sas_page.rs`, `scan_qr_code_page.rs`, `wait_for_other_page.rs`)

Because Matrix allows `<`, `>`, `"`, and `&` in display names, GTK parses anything inside the name as real Pango markup instead of plain text.

The same unescaped markup pattern also shows up in a few related places:
- Restricted room join rules in `src/session/room/join_rule.rs` (`<b>{room_name}</b>`, bound to an `AdwActionRow` subtitle where `use-markup` defaults to `true`)
- `src/components/rows/copyable_row.blp` (inherits `use-markup: true` from `AdwActionRow` while displaying raw Matrix room aliases/IDs)
- `src/login/method_page.rs` (`<span segment="word">{domain_name}</span>`)

## Suggested fix

I know the project doesn't accept LLM contributions, but if you're interested I've fixed it on my fork by escaping those strings with `.escape_markup()` (and setting `use-markup: false` on `CopyableRow`): https://github.com/bjesus/practal/commit/842bcc6fc561df580a3ec550f23c638ca0552ee2
