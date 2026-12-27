//! Collection of methods for videos.

use std::{
    ffi::OsString,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::LazyLock,
    time::{Duration, Instant},
};

use gst::prelude::*;
use gst_video::prelude::*;
use gtk::{gdk, gio, glib, glib::clone, prelude::*};
use matrix_sdk::{
    Client,
    attachment::{BaseVideoInfo, Thumbnail},
    media::UniqueKey,
};
use tokio::sync::Semaphore;
use tracing::{debug, warn};

use super::{
    FrameDimensions,
    image::{Blurhash, IMAGE_QUEUE, TextureThumbnailer},
    load_gstreamer_media_info,
};
use crate::{
    RUNTIME,
    utils::{OneshotNotifier, matrix::VisualMediaMessage},
};

/// Maximum concurrent sandboxed video thumbnailer worker processes.
static VIDEO_THUMBNAIL_SEMAPHORE: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));
/// Maximum time allowed for a video thumbnailer worker to extract one frame.
const THUMBNAIL_WORKER_TIMEOUT: Duration = Duration::from_secs(10);

/// Load information and try to generate a thumbnail for the video in the given
/// file.
pub(crate) async fn load_video_info(
    file: &gio::File,
    widget: &impl IsA<gtk::Widget>,
) -> (BaseVideoInfo, Option<Thumbnail>) {
    let mut info = BaseVideoInfo::default();

    let Some(media_info) = load_gstreamer_media_info(file).await else {
        return (info, None);
    };

    info.duration = media_info.duration().map(Into::into);

    if let Some(stream_info) = media_info
        .video_streams()
        .first()
        .and_then(|s| s.downcast_ref::<gst_pbutils::DiscovererVideoInfo>())
    {
        info.width = Some(stream_info.width().into());
        info.height = Some(stream_info.height().into());
    }

    let (thumbnail, blurhash) = generate_video_thumbnail_and_blurhash(file, widget.upcast_ref())
        .await
        .unzip();
    info.blurhash = blurhash.map(|blurhash| blurhash.0);

    (info, thumbnail)
}

/// Generate a thumbnail and a Blurhash for the video in the given file.
async fn generate_video_thumbnail_and_blurhash(
    file: &gio::File,
    widget: &gtk::Widget,
) -> Option<(Thumbnail, Blurhash)> {
    let notifier = OneshotNotifier::new("generate_video_thumbnail_and_blurhash");
    let receiver = notifier.listen();

    let pipeline = match create_thumbnailer_pipeline(&file.uri(), notifier.clone()) {
        Ok(pipeline) => pipeline,
        Err(error) => {
            warn!("Could not create pipeline for video thumbnail: {error}");
            return None;
        }
    };

    if pipeline.set_state(gst::State::Paused).is_err() {
        warn!("Could not initialize pipeline for video thumbnail");
        return None;
    }

    let bus = pipeline.bus().expect("Pipeline has a bus");

    let mut started = false;
    let _bus_guard = bus
        .add_watch(clone!(
            #[weak]
            pipeline,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move |_, message| {
                match message.view() {
                    gst::MessageView::AsyncDone(_) => {
                        if !started {
                            // AsyncDone means that the pipeline has started
                            // now.
                            if pipeline.set_state(gst::State::Playing).is_err() {
                                warn!("Could not start pipeline for video thumbnail");
                                notifier.notify();

                                return glib::ControlFlow::Break;
                            }

                            started = true;
                        }

                        glib::ControlFlow::Continue
                    }
                    gst::MessageView::Eos(_) => {
                        // We have the thumbnail or we cannot have one.
                        glib::ControlFlow::Break
                    }
                    gst::MessageView::Error(error) => {
                        warn!("Could not generate video thumbnail: {error}");
                        notifier.notify();

                        glib::ControlFlow::Break
                    }
                    _ => glib::ControlFlow::Continue,
                }
            }
        ))
        .expect("Setting bus watch succeeds");

    let texture = receiver.await;

    // Clean up.
    let _ = pipeline.set_state(gst::State::Null);
    bus.set_flushing(true);

    let texture = texture?;
    let thumbnail_blurhash = TextureThumbnailer(texture)
        .generate_thumbnail_and_blurhash(widget.scale_factor())
        .await;

    if thumbnail_blurhash.is_none() {
        warn!("Could not generate thumbnail and Blurhash from GdkTexture");
    }

    thumbnail_blurhash
}

/// Create a pipeline to get a thumbnail of the first frame.
fn create_thumbnailer_pipeline(
    uri: &str,
    notifier: OneshotNotifier<Option<gdk::Texture>>,
) -> Result<gst::Pipeline, glib::Error> {
    // Create our pipeline from a static description string and set `uri` as a
    // GObject property so special characters in the URI cannot inject GStreamer
    // pipeline syntax.
    let pipeline = gst::parse::launch("uridecodebin name=src ! videoconvert ! appsink name=sink")?
        .downcast::<gst::Pipeline>()
        .expect("Element is a pipeline");

    let src = pipeline
        .by_name("src")
        .expect("Source element is in the pipeline");
    src.set_property("uri", uri);

    let appsink = pipeline
        .by_name("sink")
        .expect("Sink element is in the pipeline")
        .downcast::<gst_app::AppSink>()
        .expect("Sink element is an appsink");

    // Do not synchronize on the clock, we only want a snapshot asap.
    appsink.set_property("sync", false);

    // Tell the appsink what format we want, for simplicity we only accept 8-bit
    // RGB.
    appsink.set_caps(Some(
        &gst_video::VideoCapsBuilder::new()
            .format(gst_video::VideoFormat::Rgbx)
            .build(),
    ));

    let mut got_snapshot = false;

    // Listen to callbacks to get the data.
    appsink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |appsink| {
                // Pull the sample out of the buffer.
                let sample = appsink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let Some(buffer) = sample.buffer() else {
                    warn!("Could not get buffer from appsink");
                    notifier.notify();

                    return Err(gst::FlowError::Error);
                };

                // Make sure that we only get a single buffer.
                if got_snapshot {
                    return Err(gst::FlowError::Eos);
                }
                got_snapshot = true;

                let Some(caps) = sample.caps() else {
                    warn!("Got video sample without caps");
                    notifier.notify();

                    return Err(gst::FlowError::Error);
                };
                let Ok(info) = gst_video::VideoInfo::from_caps(caps) else {
                    warn!("Could not parse video caps");
                    notifier.notify();

                    return Err(gst::FlowError::Error);
                };

                let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info)
                    .map_err(|_| {
                        warn!("Could not map video buffer readable");
                        notifier.notify();

                        gst::FlowError::Error
                    })?;

                if let Some(texture) = video_frame_to_texture(&frame) {
                    notifier.notify_value(Some(texture));
                    Err(gst::FlowError::Eos)
                } else {
                    warn!("Could not convert video frame to GdkTexture");
                    notifier.notify();
                    Err(gst::FlowError::Error)
                }
            })
            .build(),
    );

    Ok(pipeline)
}

/// Convert the given video frame to a `GdkTexture`.
fn video_frame_to_texture(
    frame: &gst_video::VideoFrameRef<&gst::BufferRef>,
) -> Option<gdk::Texture> {
    let format = video_format_to_memory_format(frame.format())?;
    let width = frame.width();
    let height = frame.height();
    let rowstride = frame.plane_stride()[0].try_into().ok()?;

    let texture = gdk::MemoryTexture::new(
        width.try_into().ok()?,
        height.try_into().ok()?,
        format,
        &glib::Bytes::from(frame.plane_data(0).ok()?),
        rowstride,
    )
    .upcast::<gdk::Texture>();

    Some(texture)
}

/// Convert the given `GstVideoFormat` to a `GdkMemoryFormat`.
fn video_format_to_memory_format(format: gst_video::VideoFormat) -> Option<gdk::MemoryFormat> {
    let format = match format {
        gst_video::VideoFormat::Bgrx => gdk::MemoryFormat::B8g8r8x8,
        gst_video::VideoFormat::Xrgb => gdk::MemoryFormat::X8r8g8b8,
        gst_video::VideoFormat::Rgbx => gdk::MemoryFormat::R8g8b8x8,
        gst_video::VideoFormat::Xbgr => gdk::MemoryFormat::X8b8g8r8,
        gst_video::VideoFormat::Bgra => gdk::MemoryFormat::B8g8r8a8,
        gst_video::VideoFormat::Argb => gdk::MemoryFormat::A8r8g8b8,
        gst_video::VideoFormat::Rgba => gdk::MemoryFormat::R8g8b8a8,
        gst_video::VideoFormat::Abgr => gdk::MemoryFormat::A8b8g8r8,
        gst_video::VideoFormat::Rgb => gdk::MemoryFormat::R8g8b8,
        gst_video::VideoFormat::Bgr => gdk::MemoryFormat::B8g8r8,
        _ => return None,
    };

    Some(format)
}

/// Extract a static first-frame thumbnail for a video message using an
/// isolated worker subprocess (`bwrap` sandbox when running natively, or a
/// clean-environment subprocess inside Flatpak), caching the decoded texture
/// in [`IMAGE_QUEUE`].
pub(crate) async fn extract_video_thumbnail_sandboxed(
    client: &Client,
    media_message: &VisualMediaMessage,
    max_dimensions: FrameDimensions,
) -> Option<gdk::Texture> {
    let VisualMediaMessage::Video(video) = media_message else {
        return None;
    };

    let cache_key = format!("video-frame:{}", video.source.unique_key());
    if let Some(cached) = IMAGE_QUEUE.get_cached_static_texture(&cache_key, Some(max_dimensions)) {
        return Some(cached);
    }

    let _permit = VIDEO_THUMBNAIL_SEMAPHORE.acquire().await.ok()?;

    // Re-check cache in case another task extracted the same video while we waited.
    if let Some(cached) = IMAGE_QUEUE.get_cached_static_texture(&cache_key, Some(max_dimensions)) {
        return Some(cached);
    }

    let tmp_file = match media_message.clone().into_tmp_file(client).await {
        Ok(file) => file,
        Err(error) => {
            warn!("Could not download video for thumbnail extraction: {error}");
            return None;
        }
    };
    let video_path = tmp_file.path()?;

    let texture = RUNTIME
        .spawn_blocking(move || {
            let _keep_alive = tmp_file;
            run_sandboxed_thumbnail_child(&video_path, max_dimensions)
        })
        .await
        .ok()
        .flatten()?;

    IMAGE_QUEUE.insert_cached_static_texture(cache_key, Some(max_dimensions), texture.clone());

    Some(texture)
}

/// Spawn the isolated worker subprocess and parse its raw `(w, h, RGBx)`
/// output.
fn run_sandboxed_thumbnail_child(
    video_path: &Path,
    max_dimensions: FrameDimensions,
) -> Option<gdk::Texture> {
    let self_exe = std::env::current_exe().ok()?;
    let max_w = max_dimensions.width.clamp(1, 1200);
    let max_h = max_dimensions.height.clamp(1, 1200);
    let max_w_str = max_w.to_string();
    let max_h_str = max_h.to_string();

    let in_flatpak = Path::new("/.flatpak-info").exists();
    let mut child = if !in_flatpak {
        let mut cmd = Command::new("bwrap");
        cmd.args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--ro-bind-try",
            "/usr",
            "/usr",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind-try",
            "/bin",
            "/bin",
            "--ro-bind-try",
            "/etc",
            "/etc",
            "--ro-bind-try",
            "/nix",
            "/nix",
            "--ro-bind",
        ])
        .arg(&self_exe)
        .arg("/practal")
        .arg("--ro-bind")
        .arg(video_path)
        .arg("/video")
        .args([
            "--tmpfs",
            "/tmp",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "XDG_RUNTIME_DIR",
            "/tmp",
            "--setenv",
            "GST_REGISTRY_FORK",
            "no",
            "--",
            "/practal",
            "--extract-video-thumbnail",
            "/video",
            &max_w_str,
            &max_h_str,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                debug!("bwrap unavailable for video thumbnail extraction: {error}");
                return None;
            }
        }
    } else {
        // Inside Flatpak, nested bwrap is unavailable; the app is already
        // sandboxed by Flatpak, and spawning a short-lived clean-env subprocess
        // still isolates GStreamer from the main process's memory and keys.
        let mut cmd = Command::new(&self_exe);
        cmd.args(["--extract-video-thumbnail"])
            .arg(video_path)
            .args([&max_w_str, &max_h_str])
            .env_clear()
            .env("HOME", "/tmp")
            .env("XDG_RUNTIME_DIR", "/tmp")
            .env("GST_REGISTRY_FORK", "no")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for var in [
            "PATH",
            "LD_LIBRARY_PATH",
            "GST_PLUGIN_PATH",
            "GST_PLUGIN_PATH_1_0",
            "GST_PLUGIN_SYSTEM_PATH",
            "GST_PLUGIN_SYSTEM_PATH_1_0",
        ] {
            if let Ok(val) = std::env::var(var) {
                cmd.env(var, val);
            }
        }

        cmd.spawn().ok()?
    };

    let stdout = child.stdout.take()?;
    let max_output_bytes = 8u64 + u64::from(max_w) * u64::from(max_h) * 4;
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(max_output_bytes + 1).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + THUMBNAIL_WORKER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let output = reader_handle.join().ok()?;
    let status = status?;
    if !status.success() || output.len() < 8 {
        return None;
    }

    let width = u32::from_le_bytes(output[0..4].try_into().ok()?);
    let height = u32::from_le_bytes(output[4..8].try_into().ok()?);
    if width == 0 || height == 0 || width > max_w || height > max_h {
        return None;
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    let pixels = &output[8..];
    if pixels.len() != expected_len {
        return None;
    }

    Some(
        gdk::MemoryTexture::new(
            width.try_into().ok()?,
            height.try_into().ok()?,
            gdk::MemoryFormat::R8g8b8x8,
            &glib::Bytes::from(pixels),
            (width as usize) * 4,
        )
        .upcast(),
    )
}

/// Entrypoint for the isolated `--extract-video-thumbnail` worker subprocess.
///
/// Decodes a single frame from a local video file via `filesrc ! decodebin`
/// (with hardened GStreamer registry), scales it down to fit `max_w x max_h`,
/// and writes `[width: u32 LE][height: u32 LE][RGBx bytes]` to stdout.
pub(crate) fn run_thumbnail_extractor_worker(mut args: impl Iterator<Item = OsString>) -> i32 {
    let Some(path) = args.next() else {
        return 2;
    };
    let max_w: u32 = args
        .next()
        .and_then(|s| s.to_str()?.parse().ok())
        .unwrap_or(600)
        .clamp(1, 1200);
    let max_h: u32 = args
        .next()
        .and_then(|s| s.to_str()?.parse().ok())
        .unwrap_or(400)
        .clamp(1, 1200);

    if gst::init().is_err() {
        return 1;
    }
    crate::harden_gstreamer();

    let Ok(element) =
        gst::parse::launch("filesrc name=src ! decodebin ! videoconvert ! appsink name=sink")
    else {
        return 1;
    };
    let Ok(pipeline) = element.downcast::<gst::Pipeline>() else {
        return 1;
    };
    let Some(src) = pipeline.by_name("src") else {
        return 1;
    };
    src.set_property("location", std::path::PathBuf::from(path));

    let Some(appsink) = pipeline
        .by_name("sink")
        .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
    else {
        return 1;
    };
    appsink.set_property("sync", false);
    appsink.set_max_buffers(1);
    appsink.set_caps(Some(
        &gst_video::VideoCapsBuilder::new()
            .format(gst_video::VideoFormat::Rgbx)
            .build(),
    ));

    if pipeline.set_state(gst::State::Playing).is_err() {
        let _ = pipeline.set_state(gst::State::Null);
        return 1;
    }

    let sample = appsink.try_pull_sample(gst::ClockTime::from_seconds(8));
    let _ = pipeline.set_state(gst::State::Null);

    let Some(sample) = sample else {
        return 1;
    };
    let (Some(buffer), Some(caps)) = (sample.buffer(), sample.caps()) else {
        return 1;
    };
    let Ok(info) = gst_video::VideoInfo::from_caps(caps) else {
        return 1;
    };
    let Ok(frame) = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info) else {
        return 1;
    };

    let src_w = frame.width();
    let src_h = frame.height();
    let Ok(stride) = usize::try_from(frame.plane_stride()[0]) else {
        return 1;
    };
    let Ok(src_data) = frame.plane_data(0) else {
        return 1;
    };
    if src_w == 0 || src_h == 0 || stride < (src_w as usize) * 4 {
        return 1;
    }
    let Some(min_bytes) = (src_h as usize - 1)
        .checked_mul(stride)
        .and_then(|v| v.checked_add((src_w as usize) * 4))
    else {
        return 1;
    };
    if src_data.len() < min_bytes {
        return 1;
    }

    let target = FrameDimensions {
        width: src_w,
        height: src_h,
    }
    .scale_to_fit(
        FrameDimensions {
            width: max_w,
            height: max_h,
        },
        gtk::ContentFit::ScaleDown,
    );
    let dst_w = target.width.clamp(1, max_w);
    let dst_h = target.height.clamp(1, max_h);

    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for y in 0..dst_h as usize {
        let sy = (y * src_h as usize) / dst_h as usize;
        let src_row = &src_data[sy * stride..];
        let dst_row = &mut out[y * (dst_w as usize) * 4..(y + 1) * (dst_w as usize) * 4];
        for x in 0..dst_w as usize {
            let sx = (x * src_w as usize) / dst_w as usize;
            let sp = sx * 4;
            let dp = x * 4;
            dst_row[dp..dp + 4].copy_from_slice(&src_row[sp..sp + 4]);
        }
    }

    let mut stdout = std::io::stdout().lock();
    if stdout.write_all(&dst_w.to_le_bytes()).is_err()
        || stdout.write_all(&dst_h.to_le_bytes()).is_err()
        || stdout.write_all(&out).is_err()
        || stdout.flush().is_err()
    {
        return 1;
    }

    0
}
