#![doc(
    html_logo_url = "https://raw.githubusercontent.com/bjesus/practal/main/data/icons/io.github.bjesus.Practal.svg",
    html_favicon_url = "https://raw.githubusercontent.com/bjesus/practal/main/data/icons/io.github.bjesus.Practal-symbolic.svg"
)]
#![recursion_limit = "256"]

mod account_chooser_dialog;
mod account_switcher;
mod application;
mod components;
#[rustfmt::skip]
mod config;
mod account_settings;
mod contrib;
mod error_page;
mod i18n;
mod identity_verification_view;
mod intent;
mod login;
mod prelude;
mod secret;
mod session;
mod session_list;
mod session_view;
mod system_settings;
mod user_facing_error;
mod utils;
mod window;

use std::sync::LazyLock;

use gettextrs::*;
use gtk::{
    IconTheme,
    gdk::{Display, prelude::DisplayExtManual},
    gio,
};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

use self::{application::*, config::*, i18n::*, utils::OneshotNotifier, window::Window};

/// The default tokio runtime to be used for async tasks
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Runtime::new().expect("creating tokio runtime should succeed")
});

/// The notifier to make sure that only one `GtkMediaFile` is played at a single
/// time.
static MEDIA_FILE_NOTIFIER: LazyLock<OneshotNotifier> =
    LazyLock::new(|| OneshotNotifier::new("MEDIA_FILE_NOTIFIER"));

fn main() {
    // Handle internal sandboxed video-thumbnail extraction worker mode before
    // initializing GTK, D-Bus, keyring, or any session state.
    let mut args = std::env::args_os();
    let _program = args.next();
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--extract-video-thumbnail")) {
        let code = utils::media::video::run_thumbnail_extractor_worker(args);
        std::process::exit(code);
    }

    // Initialize logger, debug is carried out via debug!, info!, warn! and
    // error!. Default to the INFO level for this crate and WARN for everything
    // else. It can be overridden with the RUST_LOG environment variable.
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("fractal=info,warn"));

    tracing_subscriber::registry()
        .with(fmt::layer().with_filter(env_filter))
        .init();

    // Prepare i18n
    // Safety: `setlocale` is safe to call because the program is
    // single-threaded.
    unsafe { setlocale(LocaleCategory::LcAll, "") };
    bindtextdomain(GETTEXT_PACKAGE, LOCALEDIR).expect("Invalid argument passed to bindtextdomain");
    textdomain(GETTEXT_PACKAGE).expect("Invalid string passed to textdomain");

    gtk::glib::set_application_name("Practal");

    gtk::init().expect("Could not start GTK4");
    configure_im_module();
    gst::init().expect("Could not initialize gst");
    harden_gstreamer();
    utils::cleanup_stale_open_tmp_dirs();

    #[cfg(target_os = "linux")]
    aperture::init(APP_ID);

    let res = gio::Resource::load(RESOURCES_FILE).expect("Could not load gresource file");
    gio::resources_register(&res);
    let ui_res = gio::Resource::load(UI_RESOURCES_FILE).expect("Could not load UI gresource file");
    gio::resources_register(&ui_res);

    IconTheme::for_display(&Display::default().unwrap())
        .add_resource_path("/org/gnome/Fractal/icons");

    let app = Application::new();
    app.run();
}

/// Configure the input method module to use.
///
/// Since GTK 4.20, the Wayland IM context no longer falls back to the simple
/// context. Compositors like Sway expose the text-input protocol even when no
/// input method daemon is running, so compose sequences and dead keys are
/// silently dropped. Force the simple context when no input method is
/// configured or running; it handles compose sequences, dead keys,
/// `~/.XCompose` and Ctrl+Shift+U.
fn configure_im_module() {
    let Some(display) = Display::default() else {
        return;
    };

    // Only the Wayland backend is affected.
    if !display.backend().is_wayland() {
        return;
    }

    // Respect an explicitly configured input method.
    if ["GTK_IM_MODULE", "QT_IM_MODULE", "XMODIFIERS"]
        .iter()
        .any(|var| std::env::var_os(var).is_some_and(|value| !value.is_empty()))
    {
        return;
    }

    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    if settings
        .gtk_im_module()
        .is_some_and(|module| !module.is_empty())
    {
        return;
    }

    if input_method_is_running() {
        return;
    }

    settings.set_gtk_im_module(Some("simple"));
}

/// Whether an input method daemon (IBus, Fcitx or Maliit) is currently running.
fn input_method_is_running() -> bool {
    if let Ok(connection) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>)
        && let Ok(reply) = connection.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
            None,
            None,
            gio::DBusCallFlags::NONE,
            1000,
            None::<&gio::Cancellable>,
        )
        && let Some((names,)) = reply.get::<(Vec<String>,)>()
        && names.iter().any(|name| is_input_method_bus_name(name))
    {
        return true;
    }

    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else {
            return false;
        };
        let comm = comm.trim().to_ascii_lowercase();
        comm.contains("ibus") || comm.contains("fcitx") || comm.contains("maliit")
    })
}

/// Whether the given D-Bus name belongs to an input method daemon.
fn is_input_method_bus_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("org.freedesktop.ibus") || name.contains("fcitx") || name.contains("maliit")
}

/// Remove network sources/sinks and playlist/adaptive-streaming demuxers from
/// the GStreamer registry so untrusted media files can never trigger outbound
/// network requests, SSRF, or manifest parsing via `playbin`/`uridecodebin`.
pub(crate) fn harden_gstreamer() {
    use gst::prelude::*;

    const BLOCKED_FACTORIES: &[&str] = &[
        // Network sources
        "souphttpsrc",
        "curlhttpsrc",
        "neonhttpsrc",
        "giosrc",
        "rtspsrc",
        "rtmpsrc",
        "rtmp2src",
        "srtsrc",
        "sdpsrc",
        "tcpclientsrc",
        "udpsrc",
        "smbsrc",
        // Network sinks
        "souphttpclientsink",
        "curlfilesink",
        "curlftpsink",
        "curlhttpsink",
        "curlsftpsink",
        "curlsmtpsink",
        "rtmpsink",
        "rtmp2sink",
        "tcpclientsink",
        "hlssink",
        "hlssink2",
        "dashsink",
        // Playlist and adaptive-streaming manifest demuxers
        "hlsdemux",
        "hlsdemux2",
        "dashdemux",
        "dashdemux2",
        "mssdemux",
        "mssdemux2",
        "sdpdemux",
        "asxdemux",
        "plsdemux",
        "avdemux_hls",
        "avdemux_dash",
        "avdemux_sdp",
        "avdemux_rtsp",
        "avdemux_rtmp",
    ];

    let registry = gst::Registry::get();
    for name in BLOCKED_FACTORIES {
        if let Some(feature) = registry.find_feature(name, gst::ElementFactory::static_type()) {
            feature.set_rank(gst::Rank::NONE);
            registry.remove_feature(&feature);
        }
    }
}
