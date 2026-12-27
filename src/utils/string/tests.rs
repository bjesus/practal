use super::linkify;

#[test]
fn linkify_text() {
    // URLs with scheme.
    let text = "https://gitlab.gnome.org/World/fractal";
    assert_eq!(
        linkify(text),
        r#"<a href="https://gitlab.gnome.org/World/fractal" title="https://gitlab.gnome.org/World/fractal">https://gitlab.gnome.org/World/fractal</a>"#
    );

    let text = "https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca";
    assert_eq!(
        linkify(text),
        r#"<a href="https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca" title="https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca">https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca</a>"#
    );

    // Email.
    let text = "admin@matrix.org";
    assert_eq!(
        linkify(text),
        r#"<a href="mailto:admin@matrix.org" title="mailto:admin@matrix.org">admin@matrix.org</a>"#
    );

    // URLs without scheme.
    let text = "gnome.org";
    assert_eq!(
        linkify(text),
        r#"<a href="https://gnome.org" title="https://gnome.org">gnome.org</a>"#
    );

    let text = "gitlab.gnome.org/World/fractal";
    assert_eq!(
        linkify(text),
        r#"<a href="https://gitlab.gnome.org/World/fractal" title="https://gitlab.gnome.org/World/fractal">gitlab.gnome.org/World/fractal</a>"#
    );

    let text = "matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca";
    assert_eq!(
        linkify(text),
        r#"<a href="https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca" title="https://matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca">matrix.to/#/!somewhere%3Aexample.org?via=elsewhere.ca</a>"#
    );

    // `matrix:` URIs.
    let text = "matrix:r/somewhere:example.org";
    assert_eq!(
        linkify(text),
        r#"<a href="matrix:r/somewhere:example.org" title="matrix:r/somewhere:example.org">matrix:r/somewhere:example.org</a>"#
    );

    let text = "matrix:roomid/somewhere:example.org?via=elsewhere.ca";
    assert_eq!(
        linkify(text),
        r#"<a href="matrix:roomid/somewhere:example.org?via=elsewhere.ca" title="matrix:roomid/somewhere:example.org?via=elsewhere.ca">matrix:roomid/somewhere:example.org?via=elsewhere.ca</a>"#
    );

    let text = "matrix:roomid/somewhere:example.org/e/event?via=elsewhere.ca";
    assert_eq!(
        linkify(text),
        r#"<a href="matrix:roomid/somewhere:example.org/e/event?via=elsewhere.ca" title="matrix:roomid/somewhere:example.org/e/event?via=elsewhere.ca">matrix:roomid/somewhere:example.org/e/event?via=elsewhere.ca</a>"#
    );

    let text = "matrix:u/alice:example.org?action=chat";
    assert_eq!(
        linkify(text),
        r#"<a href="matrix:u/alice:example.org?action=chat" title="matrix:u/alice:example.org?action=chat">matrix:u/alice:example.org?action=chat</a>"#
    );

    // Matrix identifiers.
    let text = "#somewhere:example.org";
    assert_eq!(
        linkify(text),
        r#"<a href="https://matrix.to/#/%23somewhere:example.org" title="https://matrix.to/#/%23somewhere:example.org">#somewhere:example.org</a>"#
    );

    let text = "!somewhere:example.org";
    assert_eq!(
        linkify(text),
        r#"<a href="https://matrix.to/#/!somewhere:example.org" title="https://matrix.to/#/!somewhere:example.org">!somewhere:example.org</a>"#
    );

    let text = "@someone:example.org";
    assert_eq!(
        linkify(text),
        r#"<a href="https://matrix.to/#/@someone:example.org" title="https://matrix.to/#/@someone:example.org">@someone:example.org</a>"#
    );

    // Invalid TLDs.
    let text = "gnome.invalid";
    assert_eq!(linkify(text), "gnome.invalid");

    let text = "org.gnome.fractal";
    assert_eq!(linkify(text), "org.gnome.fractal");

    // `matrix:` that is not a URI scheme.
    let text = "My homeserver for matrix: gnome.org";
    assert_eq!(
        linkify(text),
        r#"My homeserver for matrix: <a href="https://gnome.org" title="https://gnome.org">gnome.org</a>"#
    );
}

#[test]
fn linkify_escaped_multibyte_matrix_ids() {
    // Regression tests for UTF-8 boundary panics when markup-escaped characters
    // expand in the previous span before a detected domain.
    assert_eq!(
        linkify("!a€&:example.com"),
        r#"<a href="https://matrix.to/#/!a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/!a%E2%82%AC&amp;amp;:example.com">!a€&amp;:example.com</a>"#
    );
    assert_eq!(
        linkify("@a€&:example.com"),
        r#"<a href="https://matrix.to/#/@a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/@a%E2%82%AC&amp;amp;:example.com">@a€&amp;:example.com</a>"#
    );
    assert_eq!(
        linkify("#a€&:example.com"),
        r#"<a href="https://matrix.to/#/%23a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/%23a%E2%82%AC&amp;amp;:example.com">#a€&amp;:example.com</a>"#
    );
    assert_eq!(
        linkify("prefix & !a€&:example.com"),
        r#"prefix &amp; <a href="https://matrix.to/#/!a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/!a%E2%82%AC&amp;amp;:example.com">!a€&amp;:example.com</a>"#
    );
    assert_eq!(
        linkify("prefix < > \" ' @a€&:example.com suffix"),
        r#"prefix &lt; &gt; &quot; &apos; <a href="https://matrix.to/#/@a%E2%82%AC&amp;:example.com" title="https://matrix.to/#/@a%E2%82%AC&amp;amp;:example.com">@a€&amp;:example.com</a> suffix"#
    );
    assert_eq!(
        linkify("matrix:r/a€&:example.com"),
        r#"<a href="matrix:r/a€&amp;:example.com" title="matrix:r/a€&amp;amp;:example.com">matrix:r/a€&amp;:example.com</a>"#
    );
    assert_eq!(
        linkify("matrix:roomid/a€&:example.com"),
        r#"<a href="matrix:roomid/a€&amp;:example.com" title="matrix:roomid/a€&amp;amp;:example.com">matrix:roomid/a€&amp;:example.com</a>"#
    );
}

#[test]
fn linkify_blocks_disallowed_schemes() {
    for uri in [
        "file:///etc/passwd",
        "smb://example.com/share/payload",
        "ssh://user@example.com",
        "vscode://file/etc/passwd",
        "ftp://example.com/file.zip",
    ] {
        assert_eq!(linkify(uri), uri);
    }

    assert_eq!(
        linkify("http://example.com/test"),
        r#"<a href="http://example.com/test" title="http://example.com/test">http://example.com/test</a>"#
    );
}

#[test]
fn clean_string_strips_bidi_overrides() {
    use super::StrMutExt;

    let mut filename = "invoice_\u{202E}fdp.exe".to_owned();
    filename.clean_string();
    assert_eq!(filename, "invoice_fdp.exe");
}

#[test]
fn uri_and_file_safety_checks() {
    use crate::utils::{is_allowed_auth_uri, is_allowed_external_uri, is_dangerous_file_to_open};

    assert!(is_allowed_external_uri("https://example.com"));
    assert!(is_allowed_external_uri("http://example.com"));
    assert!(is_allowed_external_uri("mailto:alice@example.com"));
    assert!(!is_allowed_external_uri("file:///etc/passwd"));
    assert!(!is_allowed_external_uri("smb://attacker/share"));
    assert!(!is_allowed_external_uri("vscode://file/tmp/x"));
    assert!(!is_allowed_external_uri("ftp://example.com/a"));
    assert!(!is_allowed_external_uri("magnet:?xt=urn:btih:abc"));

    assert!(is_allowed_auth_uri("https://matrix.example.com/login"));
    assert!(is_allowed_auth_uri("http://localhost:8008/login"));
    assert!(is_allowed_auth_uri("http://127.0.0.1:8008/login"));
    assert!(is_allowed_auth_uri("http://[::1]:8008/login"));
    assert!(!is_allowed_auth_uri("http://matrix.example.com/login"));
    assert!(!is_allowed_auth_uri("file:///etc/passwd"));
    assert!(!is_allowed_auth_uri("smb://evil/share"));

    assert!(is_dangerous_file_to_open("evil.desktop", b"plain"));
    assert!(is_dangerous_file_to_open("run.SH", b"echo hi"));
    assert!(is_dangerous_file_to_open("setup.exe", b"data"));
    assert!(is_dangerous_file_to_open("page.html", b"<html></html>"));
    assert!(is_dangerous_file_to_open("photo.jpg", b"\x7fELF\x02\x01"));
    assert!(is_dangerous_file_to_open("notes.txt", b"#!/bin/sh\nid\n"));
    assert!(is_dangerous_file_to_open(
        "doc.pdf",
        b"[Desktop Entry]\nType=Application\n"
    ));
    assert!(!is_dangerous_file_to_open("report.pdf", b"%PDF-1.7\n"));
    assert!(!is_dangerous_file_to_open("notes.txt", b"hello world\n"));
    assert!(!is_dangerous_file_to_open("readme.md", b"# Title\n"));
    assert!(!is_dangerous_file_to_open("data.json", b"{\"a\": 1}\n"));
}
