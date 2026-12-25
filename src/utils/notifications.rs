use std::sync::LazyLock;

use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use regex::Regex;

/// The notification icon size, according to GNOME Shell's code.
const NOTIFICATION_ICON_SIZE: i32 = 48;

/// The colors for avatars, according to libadwaita.
// From: https://gitlab.gnome.org/GNOME/libadwaita/-/blob/817dcaa883a7a366a266c9cd626b2cf2b21e5919/src/stylesheet/widgets/_avatar.scss#L10
const AVATAR_COLOR_LIST: [(&str, &str, &str); 14] = [
    ("#cfe1f5", "#83b6ec", "#337fdc"), // blue
    ("#caeaf2", "#7ad9f1", "#0f9ac8"), // cyan
    ("#cef8d8", "#8de6b1", "#29ae74"), // green
    ("#e6f9d7", "#b5e98a", "#6ab85b"), // lime
    ("#f9f4e1", "#f8e359", "#d29d09"), // yellow
    ("#ffead1", "#ffcb62", "#d68400"), // gold
    ("#ffe5c5", "#ffa95a", "#ed5b00"), // orange
    ("#f8d2ce", "#f78773", "#e62d42"), // raspberry
    ("#fac7de", "#e973ab", "#e33b6a"), // magenta
    ("#e7c2e8", "#cb78d4", "#9945b5"), // purple
    ("#d5d2f5", "#9e91e8", "#7a59ca"), // violet
    ("#f2eade", "#e3cf9c", "#b08952"), // beige
    ("#e5d6ca", "#be916d", "#785336"), // brown
    ("#d8d7d3", "#c0bfbc", "#6e6d71"), // gray
];

/// Generate a notification icon from the given paintable.
pub(crate) fn paintable_as_notification_icon(
    paintable: &gdk::Paintable,
    scale_factor: i32,
    renderer: &gsk::Renderer,
) -> gdk::Texture {
    let img_width = f64::from(paintable.intrinsic_width());
    let img_height = f64::from(paintable.intrinsic_height());

    let mut icon_size = f64::from(NOTIFICATION_ICON_SIZE * scale_factor);
    let mut snap_width = img_width;
    let mut snap_height = img_height;
    let mut x_pos = 0.0;
    let mut y_pos = 0.0;

    if img_width > img_height {
        // Make the height fit the icon size without distorting the image, but
        // don't upscale it.
        if img_height > icon_size {
            snap_height = icon_size;
            snap_width = img_width * icon_size / img_height;
        } else {
            icon_size = img_height;
        }

        // Center the clip horizontally.
        if snap_width > icon_size {
            x_pos = ((snap_width - icon_size) / 2.0) as f32;
        }
    } else {
        // Make the width fit the icon size without distorting the image, but
        // don't upscale it.
        if img_width > icon_size {
            snap_width = icon_size;
            snap_height = img_height * icon_size / img_width;
        } else {
            icon_size = img_width;
        }

        // Center the clip vertically.
        if snap_height > icon_size {
            y_pos = ((snap_height - icon_size) / 2.0) as f32;
        }
    }

    let icon_size = icon_size as f32;
    let snapshot = gtk::Snapshot::new();

    // Clip the avatar in a circle.
    let bounds = gsk::RoundedRect::from_rect(
        graphene::Rect::new(x_pos, y_pos, icon_size, icon_size),
        icon_size / 2.0,
    );
    snapshot.push_rounded_clip(&bounds);

    paintable.snapshot(&snapshot, snap_width, snap_height);

    snapshot.pop();

    // Render the avatar.
    let node = snapshot
        .to_node()
        .expect("snapshot should convert to a node successfully");
    renderer.render_texture(node, None)
}

/// Generate a notification icon from a string.
///
/// This should match the behavior of `AdwAvatar`.
pub(crate) fn string_as_notification_icon(
    string: &str,
    scale_factor: i32,
    layout: &pango::Layout,
    renderer: &gsk::Renderer,
) -> gdk::Texture {
    // Get the avatar colors from the string hash.
    let color_nb = djb_hash(string) as usize % AVATAR_COLOR_LIST.len();
    let colors = AVATAR_COLOR_LIST[color_nb];

    let icon_size = (NOTIFICATION_ICON_SIZE * scale_factor) as f32;
    let snapshot = gtk::Snapshot::new();

    // Clip the avatar in a circle.
    let bounds = gsk::RoundedRect::from_rect(
        graphene::Rect::new(0.0, 0.0, icon_size, icon_size),
        icon_size / 2.0,
    );
    snapshot.push_rounded_clip(&bounds);

    // Construct linear gradient background.
    snapshot.append_linear_gradient(
        &graphene::Rect::new(0.0, 0.0, icon_size, icon_size),
        &graphene::Point::new(0.0, 0.0),
        &graphene::Point::new(0.0, icon_size),
        &[
            gsk::ColorStop::new(
                0.0,
                gdk::RGBA::parse(colors.1).expect("hex color should parse successfully"),
            ),
            gsk::ColorStop::new(
                1.0,
                gdk::RGBA::parse(colors.2).expect("hex color should parse successfully"),
            ),
        ],
    );

    snapshot.pop();

    // Add initials.
    // Logic copied from: https://gitlab.gnome.org/GNOME/libadwaita/-/blob/817dcaa883a7a366a266c9cd626b2cf2b21e5919/src/adw-avatar.c#L85
    let normalized = glib::normalize(string, glib::NormalizeMode::DefaultCompose);
    let first_initial = normalized
        .chars()
        .next()
        .and_then(|c| c.to_uppercase().next());
    let last_initial = normalized
        .rfind(' ')
        .and_then(|idx| (idx != normalized.len()).then(|| &normalized[idx + 1..]))
        .and_then(|s| s.chars().next())
        .and_then(|c| c.to_uppercase().next());
    let initials = first_initial
        .into_iter()
        .chain(last_initial)
        .collect::<String>();
    layout.set_text(&initials);

    // Set the proper weight and size.
    if let Some(mut font_description) = layout
        .font_description()
        .or_else(|| layout.context().font_description())
    {
        font_description.set_weight(pango::Weight::Bold);
        font_description.set_size(18 * scale_factor * pango::SCALE);
        layout.set_font_description(Some(&font_description));
    }

    // Center the layout horizontally.
    layout.set_width(icon_size as i32 * pango::SCALE);
    layout.set_alignment(pango::Alignment::Center);

    // Center the layout vertically.
    let (_, lay_height) = layout.pixel_size();
    let lay_baseline = layout.baseline() / pango::SCALE;
    // This is not really a padding but the layout reports a bigger height than
    // it seems to take and this seems like a good approximation.
    let lay_padding = lay_height - lay_baseline;
    let pos_y = (icon_size - lay_height as f32 - lay_padding as f32) / 2.0;
    snapshot.translate(&graphene::Point::new(0.0, pos_y));

    snapshot.append_layout(
        layout,
        &gdk::RGBA::parse(colors.0).expect("hex color should parse successfully"),
    );

    // Render the avatar.
    let node = snapshot
        .to_node()
        .expect("snapshot should convert to a node successfully");
    renderer.render_texture(node, None)
}

/// Compute the "djb" hash of the given string.
///
/// This is a reimplementation of `g_str_hash`, which is used by libadwaita but
/// not available in the bindings.
fn djb_hash(string: &str) -> u32 {
    let mut hash = 5381_u32;

    for byte in string.as_bytes() {
        // The algorithm is `hash * 33 + byte`, it is usually faster on
        // processors to shift the value: `hash << 5 == hash * 32`.
        hash = (hash << 5)
            .wrapping_add(hash)
            .wrapping_add(u32::from(*byte));
    }

    hash
}

/// Normalize a matched OTP code candidate by removing internal spaces or
/// dashes.
fn normalize_otp_code(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if (4..=8).contains(&digits.len()) {
        Some(digits)
    } else {
        None
    }
}

/// Regex matching an OTP keyword followed by a numeric code.
static OTP_AFTER_KEYWORD_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
        \b(?:
            (?:verification|security|login|sign-?in|auth(?:entication)?|confirmation|access|activation|reset|one[- ]time|2fa|mfa)\s+(?:code|pass(?:word|code))
            | passcode
            | otp
            | code
            | pin
            | token
            | kod
        )\b
        (?:\s+(?:is|was))?
        [\s:\-=]+
        (?:G-)?
        (\d{3,4}[\s-]\d{3,4}|\d{4,8})
        ",
    )
    .unwrap()
});

/// Regex matching a numeric code followed by an OTP keyword phrase
/// (e.g. "123456 is your Google verification code").
static OTP_BEFORE_KEYWORD_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
        \b(?:G-)?
        (\d{3,4}[\s-]\d{3,4}|\d{4,8})
        \s+is\s+(?:your|the)\s+(?:\S+\s+){0,3}
        (?:
            (?:verification|security|login|sign-?in|auth(?:entication)?|confirmation|access|activation|reset|one[- ]time|2fa|mfa)\s+(?:code|pass(?:word|code))
            | passcode
            | otp
            | code
            | pin
            | token
            | kod
        )\b
        ",
    )
    .unwrap()
});

/// Extract a numeric one-time password (OTP) code from a message body, if any.
///
/// Matches 4-to-8-digit codes associated with common OTP keywords (e.g.
/// "Your verification code is 123456", "G-123456 is your Google verification
/// code", "OTP: 123-456"). Internal spaces or dashes are stripped from the
/// returned code.
pub(crate) fn extract_otp_code(text: &str) -> Option<String> {
    let valid_match = |m: regex::Match<'_>| {
        let before = text[..m.start()].chars().next_back();
        let after_str = &text[m.end()..];
        let mut after_chars = after_str.chars();
        let after = after_chars.next();
        let after_next = after_chars.next();

        let valid_before = before.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '.');
        let valid_after = match after {
            None => true,
            Some(c) if c.is_ascii_alphanumeric() || c == ':' => false,
            Some('.' | '-') => after_next.is_none_or(|nc| !nc.is_ascii_digit()),
            Some(_) => true,
        };

        valid_before && valid_after
    };

    for regex in [&*OTP_AFTER_KEYWORD_REGEX, &*OTP_BEFORE_KEYWORD_REGEX] {
        for captures in regex.captures_iter(text) {
            if let Some(m) = captures.get(1)
                && valid_match(m)
                && let Some(code) = normalize_otp_code(m.as_str())
            {
                return Some(code);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{djb_hash, extract_otp_code};

    #[test]
    fn compute_djb_hash() {
        assert_eq!(djb_hash("Ez"), 5_862_308);
        assert_eq!(djb_hash("FY"), 5_862_308);
        assert_eq!(djb_hash("abcEzpie"), 1_686_394_568);
        assert_eq!(djb_hash(""), 5_381);
        assert_eq!(djb_hash("test"), 2_090_756_197);
        assert_eq!(djb_hash("test "), 275_477_797);
        assert_eq!(djb_hash(" test"), 176_384_293);
        assert_eq!(djb_hash("ab"), 5_863_208);
        assert_eq!(djb_hash("bA"), 5_863_208);
        assert_eq!(djb_hash("cb"), 5_863_274);
        assert_eq!(djb_hash("bC"), 5_863_210);
    }

    #[test]
    fn extract_otp_codes() {
        assert_eq!(
            extract_otp_code("Your verification code is 123456"),
            Some("123456".to_owned())
        );
        assert_eq!(
            extract_otp_code("Your login code: 482910."),
            Some("482910".to_owned())
        );
        assert_eq!(
            extract_otp_code("Use code 9876 to verify your account."),
            Some("9876".to_owned())
        );
        assert_eq!(
            extract_otp_code("Your one-time password is 123-456"),
            Some("123456".to_owned())
        );
        assert_eq!(extract_otp_code("OTP: 123 456"), Some("123456".to_owned()));
        assert_eq!(
            extract_otp_code("G-654321 is your Google verification code."),
            Some("654321".to_owned())
        );
        assert_eq!(
            extract_otp_code("847291 is your WhatsApp code"),
            Some("847291".to_owned())
        );
        assert_eq!(
            extract_otp_code("2FA code = 12345678"),
            Some("12345678".to_owned())
        );
        assert_eq!(
            extract_otp_code("Din kod är: 4321"),
            None // "är" is not in the filler words; Swedish "kod: 4321" matches:
        );
        assert_eq!(extract_otp_code("Din kod: 4321"), Some("4321".to_owned()));
        assert_eq!(
            extract_otp_code("Security code: 551122\nDo not share this code."),
            Some("551122".to_owned())
        );

        // Non-OTP messages should not match.
        assert_eq!(extract_otp_code("Meet me at 2026"), None);
        assert_eq!(extract_otp_code("Your order number is 123456"), None);
        assert_eq!(extract_otp_code("Code review at 14:30"), None);
        assert_eq!(extract_otp_code("Call me at 070-1234567"), None);
        assert_eq!(extract_otp_code("Your code is 123456789"), None);
        assert_eq!(extract_otp_code("The code is 12.3456"), None);
        assert_eq!(extract_otp_code("Hey, how are you?"), None);
    }
}
