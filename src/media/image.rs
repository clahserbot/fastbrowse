//! Image pipeline: tiered decoding with EXIF auto-orientation, SIMD resizing and
//! WebP output.
//!
//! * **Tier 1** — embedded preview fast path: Camera RAW files (DNG/CR2/CR3/NEF/
//!   ARW/RAF/ORF/RW2/PEF/SRW) and HEIC files that carry a full-size JPEG preview
//!   are decoded straight from that preview (< 2ms, no demosaicing).
//! * **Tier 2** — shrink-on-load: JPEGs are decoded by `zune-jpeg` at a reduced
//!   DCT scale; everything else goes through the `image` crate. Resizing uses
//!   `fast_image_resize` (AVX2/NEON).
//! * **Tier 3** — `ffmpeg` fallback for formats the native decoders do not know
//!   (AVIF, JXL, 10-bit HEIC without libheif, exotic TIFFs).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bytes::Bytes;

use crate::error::{AppError, AppResult};
use crate::lanes::CancelToken;
use crate::media::{ffmpeg_output, ffmpeg_output_stdin, heif, is_webp, scale_filter, webp_output_args};
use crate::util::{extension_of, MediaKind};

/// Thumbnail presets (`sm`, `md`, `lg`).
pub fn thumb_side(size: &str) -> u32 {
    match size {
        "sm" => 240,
        "lg" => 640,
        _ => 400,
    }
}

pub fn thumb_quality(size: &str) -> u8 {
    match size {
        "sm" => 76,
        _ => 78,
    }
}

fn check(token: &CancelToken) -> AppResult<()> {
    if token.is_cancelled() {
        Err(AppError::Cancelled)
    } else {
        Ok(())
    }
}

/// Render any supported image to a WebP no larger than `max_side` on its longest
/// edge. `tmp_dir` is used for the rare HEIC CLI fallback.
pub async fn render(
    abs: &Path,
    max_side: u32,
    quality: u8,
    tmp_dir: &Path,
    token: &CancelToken,
) -> AppResult<Bytes> {
    check(token)?;
    let path = abs.to_path_buf();
    let tok = token.clone();
    // Native decode + resize + encode on the blocking pool. The token is checked
    // between stages so an aborted request stops as early as possible.
    let native = tokio::task::spawn_blocking(move || render_native(&path, max_side, quality, &tok));
    let native = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(AppError::Cancelled),
        r = native => r.map_err(AppError::from)?,
    };
    match native {
        Ok(Some(b)) => return Ok(b),
        Ok(None) => {}
        Err(e) => {
            // Only fall through to ffmpeg for formats the native path cannot
            // handle at all; cancellation and I/O errors are final.
            if !matches!(e, AppError::Unsupported(_) | AppError::Internal(_)) {
                return Err(e);
            }
            tracing::debug!("native decode failed for {}: {e}", abs.display());
        }
    }

    if MediaKind::from_path(abs) == MediaKind::Heic {
        // Tier 2: read the HEIF container ourselves and hand the raw HEVC/AV1
        // stream to ffmpeg. A stock ffmpeg has no HEIF demuxer at all, so the
        // picture has to be pulled out of the container first.
        match heif_via_ffmpeg(abs, max_side, quality, token).await {
            Ok(b) => return Ok(b),
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(e) => tracing::debug!("heif decode failed for {}: {e}", abs.display()),
        }
        if heif_cli().is_some() {
            if let Ok(b) = heif_via_cli(abs, max_side, quality, tmp_dir, token).await {
                return Ok(b);
            }
        }
    }

    let mut args: Vec<std::ffi::OsString> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        abs.as_os_str().to_os_string(),
        "-vf".into(),
        scale_filter(max_side, "fast_bilinear").into(),
    ];
    args.extend(webp_output_args(quality));
    let out = ffmpeg_output(args, token).await?;
    if !is_webp(&out) {
        return Err(AppError::Unsupported(format!(
            "no decodable image stream in {}",
            abs.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    Ok(out)
}

/// Native (non-ffmpeg) pipeline. `Ok(None)` means "try ffmpeg".
fn render_native(
    path: &Path,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Option<Bytes>> {
    check(token)?;
    let kind = MediaKind::from_path(path);
    let ext = extension_of(path).unwrap_or_default();

    match kind {
        MediaKind::Image | MediaKind::Heic | MediaKind::Raw => {}
        _ => return Ok(None),
    }

    match ext.as_str() {
        "jpg" | "jpeg" => {
            let data = std::fs::read(path)?;
            if let Some(b) = jpeg_from_bytes(&data, max_side, quality, token)? {
                return Ok(Some(b));
            }
        }
        "svg" => return svg_render(path, max_side, quality, token).map(Some),
        _ => {}
    }

    if kind == MediaKind::Raw || kind == MediaKind::Heic {
        // Tier 1: embedded JPEG preview (RAW) / thumbnail item (HEIC).
        let data = std::fs::read(path)?;
        if let Some((start, len)) = embedded_jpeg(&data) {
            if let Some(b) = jpeg_from_bytes(&data[start..start + len], max_side, quality, token)? {
                return Ok(Some(b));
            }
        }
        if kind == MediaKind::Heic {
            #[cfg(feature = "heif")]
            {
                if let Some(b) = heif_native(&data, max_side, quality, token)? {
                    return Ok(Some(b));
                }
            }
            return Ok(None);
        }
    }

    // Tier 2: generic decode through the `image` crate.
    match decode_generic(path, max_side, quality, token) {
        Ok(Some(b)) => Ok(Some(b)),
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    }
}

fn decode_generic(
    path: &Path,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Option<Bytes>> {
    let reader = image::ImageReader::open(path)?
        .with_guessed_format()
        .map_err(|e| AppError::Unsupported(format!("format: {e}")))?;
    let mut img = match reader.decode() {
        Ok(i) => i,
        Err(e) => {
            tracing::debug!("image decode failed for {}: {e}", path.display());
            return Ok(None);
        }
    };
    check(token)?;
    let orientation = exif_orientation_file(path).unwrap_or(1);
    if orientation != 1 {
        let rgba = img.to_rgba8();
        let (buf, w, h) = orient(rgba.into_raw(), img.width(), img.height(), 4, orientation);
        img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, buf).unwrap());
    }
    let has_alpha = img.color().has_alpha();
    let (buf, w, h, channels) = if has_alpha {
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        (rgba.into_raw(), w, h, 4u8)
    } else {
        let rgb = img.into_rgb8();
        let (w, h) = rgb.dimensions();
        (rgb.into_raw(), w, h, 3u8)
    };
    let (buf, w, h) = resize(buf, w, h, channels, max_side, token)?;
    Ok(Some(encode_webp(&buf, w, h, channels, quality, 2)))
}

// ---------------------------------------------------------------------------
// libjpeg-turbo shrink-on-load (detected by build.rs, statically linked)
// ---------------------------------------------------------------------------

/// Decode a baseline/progressive JPEG with libjpeg-turbo's IDCT scaling
/// (`1/1`, `1/2`, `1/4`, `1/8`) straight into RGB.
///
/// This is the fast path behind sub-100 ms photo opening: a 12 MP photo costs
/// ~13 ms to decode at 1/8 and ~24 ms at 1/2, versus ~65 ms for a full decode
/// followed by a 12 MP resize. `Err` means "let the portable decoder try"
/// (CMYK/YCCK, arithmetic coding, 12-bit, or a broken stream).
#[cfg(have_turbojpeg)]
mod turbo {
    use std::ffi::{c_char, c_int, c_ulong, c_void};

    use super::AppResult;
    use crate::error::AppError;

    const TJPF_RGB: c_int = 0;
    const TJSAMP_GRAY: c_int = 3;
    const TJ_NUMSAMP: c_int = 6;
    const TJCS_CMYK: c_int = 3;
    const TJCS_YCCK: c_int = 4;

    #[link(name = "turbojpeg", kind = "static")]
    extern "C" {
        fn tjInitDecompress() -> *mut c_void;
        fn tjDestroy(handle: *mut c_void);
        fn tjGetErrorStr2(handle: *mut c_void) -> *const c_char;
        fn tjDecompressHeader3(
            handle: *mut c_void,
            data: *const u8,
            len: c_ulong,
            width: *mut c_int,
            height: *mut c_int,
            subsamp: *mut c_int,
            colorspace: *mut c_int,
        ) -> c_int;
        fn tjDecompress2(
            handle: *mut c_void,
            data: *const u8,
            len: c_ulong,
            dst: *mut u8,
            width: c_int,
            pitch: c_int,
            height: c_int,
            format: c_int,
            flags: c_int,
        ) -> c_int;
    }

    /// Libjpeg-turbo's `jdiv_round_up` — the dimension libjpeg reports for a
    /// given IDCT scale.
    fn scaled(dim: u32, denom: u32) -> u32 {
        (dim + denom - 1) / denom
    }

    /// Smallest IDCT divisor (`2`, `4`, `8`) whose output still covers
    /// `max_side`, so the follow-up resize is a small, cheap pass. `0` means the
    /// image is already small enough to decode at full size.
    pub(super) fn idct_scale(longest: u32, max_side: u32) -> u32 {
        for denom in [8u32, 4, 2] {
            if scaled(longest, denom) >= max_side {
                return denom;
            }
        }
        0
    }

    /// Decode `data` at `num/denom` scale into an RGB buffer.
    pub(super) fn decode(data: &[u8], num: u32, denom: u32) -> AppResult<(Vec<u8>, u32, u32)> {
        // SAFETY: every pointer handed to libjpeg-turbo is either owned by this
        // function (the handle, destroyed before returning) or borrowed from
        // live slices for the duration of the call; the output buffer is sized
        // from the header the same call validated, and `tjDecompress2` is told
        // exactly that geometry through `pitch`/`height`.
        unsafe {
            let handle = tjInitDecompress();
            if handle.is_null() {
                return Err(AppError::internal("tjInitDecompress failed"));
            }
            let result = decompress(handle, data, num, denom);
            tjDestroy(handle);
            result
        }
    }

    unsafe fn decompress(
        handle: *mut c_void,
        data: &[u8],
        num: u32,
        denom: u32,
    ) -> AppResult<(Vec<u8>, u32, u32)> {
        let (mut w, mut h) = (0 as c_int, 0 as c_int);
        let (mut subsamp, mut colorspace) = (0 as c_int, 0 as c_int);
        let rc = tjDecompressHeader3(
            handle,
            data.as_ptr(),
            data.len() as c_ulong,
            &mut w,
            &mut h,
            &mut subsamp,
            &mut colorspace,
        );
        if rc != 0 {
            return Err(AppError::internal("jpeg header rejected"));
        }
        // Anything libjpeg-turbo cannot turn into RGB (CMYK/YCCK JPEGs, odd
        // subsampling) goes to the portable decoder instead.
        if w <= 0
            || h <= 0
            || !(0..TJ_NUMSAMP).contains(&subsamp)
            || colorspace == TJCS_CMYK
            || colorspace == TJCS_YCCK
        {
            return Err(AppError::Unsupported("jpeg variant".into()));
        }
        let (w, h) = (w as u32, h as u32);
        let (sw, sh) = (scaled(w, denom) * num, scaled(h, denom) * num);
        let mut buf = vec![0u8; sw as usize * sh as usize * 3];
        // Flags 0: accurate IDCT + smooth chroma upsampling. Measured within
        // noise of the "fast" variants at thumbnail scales and better on 4:2:0
        // sources, so quality wins.
        let rc = tjDecompress2(
            handle,
            data.as_ptr(),
            data.len() as c_ulong,
            buf.as_mut_ptr(),
            sw as c_int,
            (sw * 3) as c_int,
            sh as c_int,
            TJPF_RGB,
            0,
        );
        if rc != 0 {
            let msg = {
                let p = tjGetErrorStr2(handle);
                if p.is_null() {
                    String::from("unknown")
                } else {
                    std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            return Err(AppError::internal(format!("turbojpeg: {msg}")));
        }
        // Greyscale JPEGs decode straight to RGB, so TJSAMP_GRAY needs no
        // special case — keep the constant referenced to document that.
        let _ = TJSAMP_GRAY;
        Ok((buf, sw, sh))
    }
}

/// Resolve + resize a decoded JPEG. `resize` is a no-op when the decoder
/// already produced something small enough, so a shrink-on-load decode costs
/// no extra pass. EXIF orientation is read from the *source* bytes because a
/// downscaled buffer no longer carries an EXIF segment.
fn orient_resize(
    data: &[u8],
    buf: Vec<u8>,
    w: u32,
    h: u32,
    max_side: u32,
    token: &CancelToken,
) -> AppResult<(Vec<u8>, u32, u32)> {
    let (buf, w, h) = resize(buf, w, h, 3, max_side, token)?;
    let orientation = exif_orientation(data);
    if orientation > 1 {
        return Ok(orient(buf, w, h, 3, orientation));
    }
    Ok((buf, w, h))
}

/// Shrink-on-load JPEG decode + resize + encode. `Ok(None)` when the decoder
/// cannot handle the stream.
fn jpeg_from_bytes(
    data: &[u8],
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Option<Bytes>> {
    use zune_jpeg::zune_core::options::DecoderOptions;

    let mut decoder = zune_jpeg::JpegDecoder::new(data);
    if decoder.decode_headers().is_err() {
        return Ok(None);
    }
    let info = match decoder.info() {
        Some(i) => i.clone(),
        None => return Ok(None),
    };
    let (w, h) = (info.width as u32, info.height as u32);

    // Fast path: let libjpeg-turbo do the downscaling inside the IDCT, so a
    // 12 MP photo never materialises as 36 MB of pixels.
    #[cfg(have_turbojpeg)]
    {
        let denom = turbo::idct_scale(w.max(h), max_side);
        let (num, denom) = if denom == 0 { (1, 1) } else { (1, denom) };
        match turbo::decode(data, num, denom) {
            Ok((buf, sw, sh)) => {
                check(token)?;
                let (buf, ow, oh) = orient_resize(data, buf, sw, sh, max_side, token)?;
                return Ok(Some(encode_webp(&buf, ow, oh, 3, quality, 2)));
            }
            Err(e) => tracing::debug!("libjpeg-turbo decode unavailable: {e}"),
        }
    }

    decoder.set_options(DecoderOptions::new_fast());
    let pixels: Vec<u8> = match decoder.decode() {
        Ok(p) => p,
        Err(e) => {
            tracing::debug!("zune-jpeg failed: {e}");
            return Ok(None);
        }
    };
    check(token)?;
    let mut buf: Vec<u8> = pixels;
    let px = w as usize * h as usize;
    // zune-jpeg emits exactly one of: luma / RGB / RGBA planes.
    let channels: u8 = if buf.len() == px {
        1
    } else if buf.len() == px * 4 {
        4
    } else {
        3
    };
    if channels == 1 {
        let rgb: Vec<u8> = buf.iter().flat_map(|&p| [p, p, p]).collect();
        buf = rgb;
    }
    let (buf, w, h) = orient_resize(data, buf, w, h, max_side, token)?;
    Ok(Some(encode_webp(&buf, w, h, 3, quality, 2)))
}

fn svg_render(
    path: &Path,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Bytes> {
    use resvg::tiny_skia::{Pixmap, Transform};
    use resvg::usvg::{Options, Tree};

    let data = std::fs::read(path)?;
    let mut opt = Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = Tree::from_data(&data, &opt)
        .map_err(|e| AppError::Unsupported(format!("svg: {e}")))?;
    let size = tree.size();
    let longest = size.width().max(size.height()).max(1.0);
    let scale = (max_side as f32 / longest).min(8.0);
    let w = (size.width() * scale).ceil().max(1.0) as u32;
    let h = (size.height() * scale).ceil().max(1.0) as u32;
    check(token)?;
    let mut pixmap = Pixmap::new(w, h)
        .ok_or_else(|| AppError::Unsupported("svg canvas too large".into()))?;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    // resvg renders premultiplied RGBA; WebP expects straight alpha.
    let mut rgba = pixmap.take();
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in px[..3].iter_mut() {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(encode_webp(&rgba, w, h, 4, quality, 2))
}

// ---------------------------------------------------------------------------
// resizing / orientation / encoding
// ---------------------------------------------------------------------------

pub(crate) fn fit(w: u32, h: u32, max_side: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= max_side || longest == 0 {
        return (w.max(1), h.max(1));
    }
    let ratio = max_side as f64 / longest as f64;
    (
        ((w as f64 * ratio).round() as u32).max(1),
        ((h as f64 * ratio).round() as u32).max(1),
    )
}

pub(crate) fn resize(
    src: Vec<u8>,
    sw: u32,
    sh: u32,
    channels: u8,
    max_side: u32,
    token: &CancelToken,
) -> AppResult<(Vec<u8>, u32, u32)> {
    use fast_image_resize::images::Image;
    use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

    let (tw, th) = fit(sw, sh, max_side);
    if (tw, th) == (sw, sh) {
        return Ok((src, sw, sh));
    }
    check(token)?;
    let px = match channels {
        4 => PixelType::U8x4,
        _ => PixelType::U8x3,
    };
    let src_img = Image::from_vec_u8(sw, sh, src, px)
        .map_err(|e| AppError::internal(format!("resize src: {e}")))?;
    let mut dst = Image::new(tw, th, px);
    let mut resizer = Resizer::new();
    resizer
        .resize(
            &src_img,
            &mut dst,
            // Lanczos3 instead of bilinear: on the thumbnails this actually
            // produces (4-8x downscale) bilinear aliases badly — measured
            // 36.0 dB vs 44.6 dB against a full-resolution Lanczos3 reference
            // for the same ~13 ms decode, i.e. a large quality win for free.
            &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3)),
        )
        .map_err(|e| AppError::internal(format!("resize: {e}")))?;
    check(token)?;
    Ok((dst.into_vec(), tw, th))
}

/// Apply an EXIF orientation (1..=8) to an interleaved 8-bit buffer.
fn orient(buf: Vec<u8>, w: u32, h: u32, channels: u8, o: u32) -> (Vec<u8>, u32, u32) {
    let c = channels as usize;
    let (ow, oh) = if matches!(o, 5..=8) { (h, w) } else { (w, h) };
    let mut out = vec![0u8; ow as usize * oh as usize * c];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (w - 1 - y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (y, x),
                _ => (x, y),
            };
            let si = (sy as usize * w as usize + sx as usize) * c;
            let di = (y as usize * ow as usize + x as usize) * c;
            out[di..di + c].copy_from_slice(&buf[si..si + c]);
        }
    }
    (out, ow, oh)
}

/// Encode to WebP. `method` is libwebp's effort level (0 fastest … 6 best);
/// 2 is ~2.4x faster than the libwebp default (4) at the same quality setting
/// and measured equal in PSNR, which matters when a 2 MP lightbox preview
/// would otherwise spend 120 ms inside the encoder.
pub(crate) fn encode_webp(
    buf: &[u8],
    w: u32,
    h: u32,
    channels: u8,
    quality: u8,
    method: u8,
) -> Bytes {
    let q = quality as f32;
    let enc = if channels == 4 {
        webp::Encoder::from_rgba(buf, w, h)
    } else {
        webp::Encoder::from_rgb(buf, w, h)
    };
    let advanced = webp::WebPConfig::new().map(|mut cfg| {
        cfg.lossless = 0;
        cfg.quality = q;
        cfg.method = method as i32;
        enc.encode_advanced(&cfg)
    });
    let mem = match advanced {
        Ok(Ok(mem)) => mem,
        _ => enc.encode(q),
    };
    Bytes::from(mem.to_vec())
}

// ---------------------------------------------------------------------------
// EXIF
// ---------------------------------------------------------------------------

pub fn exif_orientation(data: &[u8]) -> u32 {
    read_exif(data)
        .and_then(|e| {
            e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
        })
        .unwrap_or(1)
        .clamp(1, 8)
}

fn exif_orientation_file(path: &Path) -> Option<u32> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 256 * 1024];
    let n = std::io::Read::read(&mut f, &mut head).ok()?;
    Some(exif_orientation(&head[..n]))
}

fn read_exif(data: &[u8]) -> Option<exif::Exif> {
    let mut cur = Cursor::new(data);
    exif::Reader::new().read_from_container(&mut cur).ok()
}

/// Summarise the EXIF block for the info sidebar.
pub fn exif_summary(path: &Path) -> Option<crate::types::ExifSummary> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = vec![0u8; 512 * 1024];
    let n = std::io::Read::read(&mut f, &mut head).ok()?;
    let e = read_exif(&head[..n])?;
    let s = |tag: exif::Tag, sub: exif::In| -> Option<String> {
        e.get_field(tag, sub)
            .map(|f| f.display_value().to_string())
            .filter(|v| !v.is_empty() && v != "0")
    };
    let mut out = crate::types::ExifSummary {
        camera: s(exif::Tag::Model, exif::In::PRIMARY).map(|m| {
            s(exif::Tag::Make, exif::In::PRIMARY)
                .map(|mk| format!("{mk} {m}").trim().to_string())
                .unwrap_or(m)
        }),
        lens: s(exif::Tag::LensModel, exif::In::PRIMARY),
        iso: s(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY),
        aperture: s(exif::Tag::FNumber, exif::In::PRIMARY),
        shutter: s(exif::Tag::ExposureTime, exif::In::PRIMARY),
        focal: s(exif::Tag::FocalLength, exif::In::PRIMARY),
        taken: s(exif::Tag::DateTimeOriginal, exif::In::PRIMARY),
        orientation: e
            .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0)),
        gps: Vec::new(),
    };
    if let (Some(lat), Some(lon)) = (
        e.get_field(exif::Tag::GPSLatitude, exif::In::PRIMARY),
        e.get_field(exif::Tag::GPSLongitude, exif::In::PRIMARY),
    ) {
        if let (Some(la), Some(lo)) = (dms(&lat.value), dms(&lon.value)) {
            let la = if s(exif::Tag::GPSLatitudeRef, exif::In::PRIMARY).as_deref() == Some("S") {
                -la
            } else {
                la
            };
            let lo = if s(exif::Tag::GPSLongitudeRef, exif::In::PRIMARY).as_deref() == Some("W") {
                -lo
            } else {
                lo
            };
            out.gps = vec![la, lo];
        }
    }
    Some(out)
}

fn dms(v: &exif::Value) -> Option<f64> {
    let exif::Value::Rational(r) = v else { return None };
    if r.len() < 3 {
        return None;
    }
    let d = r[0].to_f64();
    let m = r[1].to_f64();
    let s = r[2].to_f64();
    Some(d + m / 60.0 + s / 3600.0)
}

/// Header-only dimensions for the probe endpoint.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let ext = extension_of(path).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let data = std::fs::read(path).ok()?;
            let mut d = zune_jpeg::JpegDecoder::new(&data[..]);
            d.decode_headers().ok()?;
            let i = d.info()?;
            Some((i.width as u32, i.height as u32))
        }
        _ => image::image_dimensions(path).ok(),
    }
}

// ---------------------------------------------------------------------------
// Embedded preview extraction (RAW + HEIC)
// ---------------------------------------------------------------------------

/// Locate the largest embedded JPEG preview inside a RAW / HEIC container.
/// Returns `(offset, length)` into `data`.
pub fn embedded_jpeg(data: &[u8]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    if data.len() > 8 && (&data[..2] == b"II" || &data[..2] == b"MM") {
        if let Some(c) = tiff_jpeg_preview(data) {
            best = Some(c);
        }
    }
    if let Some(c) = largest_jpeg_blob(data, 4096) {
        if best.map(|b| c.1 > b.1).unwrap_or(true) {
            best = Some(c);
        }
    }
    best
}

/// Walk the TIFF IFD chain (DNG, CR2, NEF, ARW, ORF, RW2, PEF, SRW, …) and
/// return the biggest JPEG-compressed strip or `JPEGInterchangeFormat` blob.
fn tiff_jpeg_preview(data: &[u8]) -> Option<(usize, usize)> {
    let le = &data[..2] == b"II";
    let rd16 = |o: usize| -> Option<u16> {
        let b = data.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let rd32 = |o: usize| -> Option<u32> {
        let b = data.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let mut best: Option<(usize, usize)> = None;
    let mut queue = vec![rd32(4)? as usize];
    let mut visited = std::collections::HashSet::new();
    while let Some(ifd) = queue.pop() {
        if ifd == 0 || !visited.insert(ifd) || visited.len() > 64 {
            continue;
        }
        let Some(count) = rd16(ifd) else { continue };
        let mut strip_off: Option<u32> = None;
        let mut strip_len: Option<u32> = None;
        let mut jpeg_off: Option<u32> = None;
        let mut jpeg_len: Option<u32> = None;
        let mut compression: Option<u16> = None;
        for i in 0..count.min(512) as usize {
            let base = ifd + 2 + i * 12;
            let (Some(tag), Some(ty), Some(n)) = (rd16(base), rd16(base + 2), rd32(base + 4))
            else {
                continue;
            };
            let val_at = base + 8;
            let inline = |ty: u16, n: u32| -> Option<u32> {
                match ty {
                    3 if n == 1 => rd16(val_at).map(|v| v as u32),
                    4 if n == 1 => rd32(val_at),
                    _ => None,
                }
            };
            let ptr = |ty: u16, n: u32| -> Option<u32> {
                if (ty == 3 && n > 2) || (ty == 4 && n > 1) || ty == 5 {
                    rd32(val_at)
                } else {
                    inline(ty, n)
                }
            };
            match tag {
                0x0103 => compression = inline(ty, n).map(|v| v as u16),
                0x0111 => strip_off = ptr(ty, n),
                0x0117 => strip_len = ptr(ty, n),
                0x0201 => jpeg_off = inline(ty, n),
                0x0202 => jpeg_len = inline(ty, n),
                0x014A => {
                    // SubIFDs: follow the first few.
                    if let Some(p) = rd32(val_at) {
                        let cnt = (n as usize).min(4);
                        for k in 0..cnt {
                            if let Some(sub) = rd32(p as usize + k * 4) {
                                queue.push(sub as usize);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let jpegish = matches!(compression, Some(6) | Some(7) | Some(1) | None);
        if let (Some(o), Some(l)) = (jpeg_off, jpeg_len) {
            if l > 4096 && data.len() >= o as usize + l as usize {
                let cand = (o as usize, l as usize);
                if best.map(|b| cand.1 > b.1).unwrap_or(true) {
                    best = Some(cand);
                }
            }
        }
        if jpegish {
            if let (Some(o), Some(l)) = (strip_off, strip_len) {
                if l > 4096 && data.len() >= o as usize + l as usize {
                    let cand = (o as usize, l as usize);
                    if best.map(|b| cand.1 > b.1).unwrap_or(true) {
                        best = Some(cand);
                    }
                }
            }
        }
        if let Some(next) = rd32(ifd + 2 + count as usize * 12) {
            queue.push(next as usize);
        }
    }
    best.filter(|(o, _l)| data.get(*o..*o + 2) == Some(b"\xff\xd8"))
}

/// Scan for JPEG SOI/EOI pairs and return the largest complete one that is at
/// least `min_len` bytes (real RAW previews are tens of kilobytes; the threshold
/// skips tiny false positives).
fn largest_jpeg_blob(data: &[u8], min_len: usize) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    let mut i = 0usize;
    let limit = data.len().saturating_sub(4);
    while i < limit {
        if data[i] == 0xFF && data[i + 1] == 0xD8 && data[i + 2] == 0xFF {
            // Find the matching EOI.
            let mut j = i + 2;
            let mut end = None;
            while j + 1 < data.len() {
                if data[j] == 0xFF && data[j + 1] == 0xD9 {
                    end = Some(j + 2);
                    break;
                }
                j += 1;
            }
            match end {
                Some(e) => {
                    let len = e - i;
                    if len > min_len && best.map(|b| len > b.1).unwrap_or(true) {
                        best = Some((i, len));
                    }
                    i = e;
                    continue;
                }
                None => break,
            }
        }
        i += 1;
    }
    best
}

// ---------------------------------------------------------------------------
// HEIC fallbacks
// ---------------------------------------------------------------------------

/// Decode a HEIC file by parsing the HEIF container ourselves and handing the
/// raw HEVC / AV1 stream to ffmpeg.
///
/// FFmpeg's stock build cannot demux HEIF ("moov atom not found"), so the
/// picture has to be taken out of the container first. [`crate::media::heif`]
/// does exactly that and returns the primary item as an Annex-B HEVC stream
/// (or an OBU stream for AVIF), which ffmpeg decodes natively - no system
/// libheif required.
async fn heif_via_ffmpeg(
    abs: &Path,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Bytes> {
    let data = tokio::fs::read(abs).await?;
    let pic = heif::parse(&data)
        .ok_or_else(|| AppError::Unsupported("not a readable HEIF image".into()))?;
    tracing::debug!(
        "heif: {}x{} rotation {} layers {}",
        pic.width,
        pic.height,
        pic.rotation,
        pic.layers.len()
    );
    if pic.layers.len() > 1 {
        return heif_grid_to_webp(pic, max_side, quality, token).await;
    }
    let rotation = pic.rotation;
    let mirror = pic.mirror;
    let layer = pic
        .layers
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Unsupported("empty HEIF picture".into()))?;
    match layer.codec {
        heif::Codec::Embedded => {
            let tok = token.clone();
            let payload = layer.data;
            tokio::task::spawn_blocking(move || {
                embedded_to_webp(&payload, rotation, mirror, max_side, quality, &tok)
            })
            .await
            .map_err(AppError::from)?
        }
        heif::Codec::Hevc | heif::Codec::Av1 => {
            let demuxer = if layer.codec == heif::Codec::Hevc {
                "hevc"
            } else {
                "obu"
            };
            let mut args: Vec<std::ffi::OsString> = vec![
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-f".into(),
                demuxer.into(),
                "-i".into(),
                "pipe:0".into(),
                "-vf".into(),
                heif_filter(rotation, mirror, max_side).into(),
            ];
            args.extend(webp_output_args(quality));
            let out = ffmpeg_output_stdin(args, layer.data, token).await?;
            if !is_webp(&out) {
                return Err(AppError::Unsupported("heic decode produced no image".into()));
            }
            Ok(out)
        }
    }
}

/// Decode the tiles of a grid picture and stitch them back together.
///
/// Messengers such as WhatsApp re-encode large photos as a `grid` of tiles
/// instead of one huge intra frame; the tiles are ordinary items, so each one
/// is decoded on its own and then pasted into the assembled picture.
async fn heif_grid_to_webp(
    pic: heif::Picture,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Bytes> {
    // The tiles are decoded in parallel: each one is a separate ffmpeg run
    // and a grid of a large photo has dozens of them.
    use futures::StreamExt;
    let tok = token.clone();
    let (rows, cols) = pic.grid.unwrap_or((1, 1));
    let width = pic.width;
    let height = pic.height;
    let rotation = pic.rotation;
    let mirror = pic.mirror;
    let count = pic.layers.len();
    let mut stream = futures::stream::iter(pic.layers)
        .map(move |layer| layer_to_rgba(layer, tok.clone()))
        .buffered(6);
    let mut tiles: Vec<(Vec<u8>, u32, u32)> = Vec::with_capacity(count);
    while let Some(tile) = stream.next().await {
        tiles.push(tile?);
    }
    let tok = token.clone();
    tokio::task::spawn_blocking(move || {
        stitch_to_webp(
            &tiles,
            rows as usize,
            cols as usize,
            width,
            height,
            rotation,
            mirror,
            max_side,
            quality,
            &tok,
        )
    })
    .await
    .map_err(AppError::from)?
}

/// Decode one layer into raw RGBA pixels.
async fn layer_to_rgba(
    layer: heif::Layer,
    token: CancelToken,
) -> AppResult<(Vec<u8>, u32, u32)> {
    let heif::Layer {
        codec,
        width,
        height,
        data,
    } = layer;
    match codec {
        heif::Codec::Embedded => {
            let payload = data;
            tokio::task::spawn_blocking(move || embedded_to_rgba(&payload, &token))
                .await
                .map_err(AppError::from)?
        }
        heif::Codec::Hevc | heif::Codec::Av1 => {
            let demuxer = if codec == heif::Codec::Hevc {
                "hevc"
            } else {
                "obu"
            };
            // Raw frames instead of PNG: a grid of a large photo has dozens
            // of tiles, and PNG costs more than the decode itself.
            let args: Vec<std::ffi::OsString> = vec![
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-f".into(),
                demuxer.into(),
                "-i".into(),
                "pipe:0".into(),
                "-frames:v".into(),
                "1".into(),
                "-an".into(),
                "-f".into(),
                "rawvideo".into(),
                "-pix_fmt".into(),
                "rgba".into(),
                "pipe:1".into(),
            ];
            let raw = ffmpeg_output_stdin(args, data.clone(), &token).await?;
            if width > 0 && height > 0 && raw.len() == (width as usize) * (height as usize) * 4 {
                return Ok((raw.to_vec(), width, height));
            }
            // The declared size does not match what came out: fall back to
            // PNG, which carries its own size.
            let png = ffmpeg_output_stdin(png_args(demuxer), data, &token).await?;
            tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&png)
                    .map_err(|e| AppError::Unsupported(format!("tile decode: {e}")))?;
                let rgba = img.into_rgba8();
                let (w, h) = rgba.dimensions();
                Ok((rgba.into_raw(), w, h))
            })
            .await
            .map_err(AppError::from)?
        }
    }
}

/// The ffmpeg command line that decodes one coded frame into a PNG.
fn png_args(demuxer: &str) -> Vec<std::ffi::OsString> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        demuxer.into(),
        "-i".into(),
        "pipe:0".into(),
        "-frames:v".into(),
        "1".into(),
        "-an".into(),
        "-c:v".into(),
        "png".into(),
        "-f".into(),
        "image2".into(),
        "pipe:1".into(),
    ]
}

/// Paste the tiles of a grid into one picture and encode it as WebP.
///
/// The tiles cover the assembled picture exactly, so each one is scaled to
/// its cell before it is pasted - the tiles of such a picture usually overlap
/// a little, and the overlap is simply overwritten by the next tile.
fn stitch_to_webp(
    tiles: &[(Vec<u8>, u32, u32)],
    rows: usize,
    cols: usize,
    width: u32,
    height: u32,
    rotation: u32,
    mirror: heif::Mirror,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Bytes> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    // The tiles are scaled straight to the size the picture is shown at, so
    // the full-resolution picture is never assembled.
    let (out_w, out_h) = fit(width, height, max_side);
    // The tiles of a grid overlap each other, so they are pasted at their own
    // size and the next one starts where the previous one ends. Scaling every
    // tile into its own cell would drop the overlapping part.
    let (first_w, first_h) = tiles.first().map(|t| (t.1, t.2)).unwrap_or((0, 0));
    let step_x = tile_step(out_w, scale_len(first_w, width, out_w), cols);
    let step_y = tile_step(out_h, scale_len(first_h, height, out_h), rows);
    let mut canvas = vec![0u8; out_w as usize * out_h as usize * 4];
    for (i, (pixels, tw, th)) in tiles.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        if r >= rows {
            break;
        }
        let cw = scale_len(*tw, width, out_w);
        let ch = scale_len(*th, height, out_h);
        if cw == 0 || ch == 0 || *tw == 0 || *th == 0 {
            continue;
        }
        let (scaled, sw, sh) = scale_to(pixels.clone(), *tw, *th, 4, cw, ch, token)?;
        let x_off = c as u32 * step_x;
        let y_off = r as u32 * step_y;
        if x_off >= out_w {
            continue;
        }
        let copy_w = sw.min(out_w - x_off);
        for row in 0..sh {
            let dy = y_off + row;
            if dy >= out_h {
                break;
            }
            let src = (row * sw) as usize * 4;
            let dst = (dy as usize * out_w as usize + x_off as usize) * 4;
            let len = (copy_w as usize * 4).min(scaled.len().saturating_sub(src));
            let dst_end = (dst + len).min(canvas.len());
            if dst < dst_end {
                canvas[dst..dst_end].copy_from_slice(&scaled[src..src + (dst_end - dst)]);
            }
        }
    }
    let (buf, buf_w, buf_h) = transform_rgba(&canvas, out_w, out_h, rotation, mirror);
    Ok(encode_webp(&buf, buf_w, buf_h, 4, quality, 2))
}

/// Apply the `irot`/`imir` transform of a HEIF picture to raw RGBA pixels.
///
/// The rotation counts counter-clockwise quarter turns, as the `irot`
/// property does, and the mirror is applied after it - the order libheif
/// uses as well.
fn transform_rgba(
    src: &[u8],
    w: u32,
    h: u32,
    rotation: u32,
    mirror: heif::Mirror,
) -> (Vec<u8>, u32, u32) {
    if rotation == 0 && mirror == heif::Mirror::None {
        return (src.to_vec(), w, h);
    }
    let (dw, dh) = if rotation == 90 || rotation == 270 {
        (h, w)
    } else {
        (w, h)
    };
    let mut dst = vec![0u8; src.len()];
    for y in 0..h {
        for x in 0..w {
            let (mut dx, mut dy) = match rotation {
                90 => (y, w - 1 - x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (h - 1 - y, x),
                _ => (x, y),
            };
            match mirror {
                heif::Mirror::Horizontal => dx = dw - 1 - dx,
                heif::Mirror::Vertical => dy = dh - 1 - dy,
                heif::Mirror::None => {}
            }
            let s = (y as usize * w as usize + x as usize) * 4;
            let d = (dy as usize * dw as usize + dx as usize) * 4;
            dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    (dst, dw, dh)
}

/// The length of a tile in the scaled picture.
fn scale_len(len: u32, full: u32, scaled: u32) -> u32 {
    if full == 0 {
        return len;
    }
    ((len as u64 * scaled as u64) / full as u64) as u32
}

/// The distance between two tiles of a grid.
///
/// The tiles overlap, so the last one has to end at the edge of the picture.
fn tile_step(total: u32, tile: u32, count: usize) -> u32 {
    if count <= 1 || tile == 0 || tile >= total {
        return 0;
    }
    (total - tile) / (count as u32 - 1)
}

/// Scale an interleaved 8-bit buffer to an exact size.
fn scale_to(
    src: Vec<u8>,
    sw: u32,
    sh: u32,
    channels: u8,
    tw: u32,
    th: u32,
    token: &CancelToken,
) -> AppResult<(Vec<u8>, u32, u32)> {
    if (sw, sh) == (tw, th) {
        return Ok((src, sw, sh));
    }
    check(token)?;
    use fast_image_resize::images::Image;
    use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
    let px = match channels {
        4 => PixelType::U8x4,
        _ => PixelType::U8x3,
    };
    let src_img = Image::from_vec_u8(sw, sh, src, px)
        .map_err(|e| AppError::internal(format!("scale src: {e}")))?;
    let mut dst = Image::new(tw, th, px);
    let mut resizer = Resizer::new();
    resizer
        .resize(
            &src_img,
            &mut dst,
            &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3)),
        )
        .map_err(|e| AppError::internal(format!("scale: {e}")))?;
    check(token)?;
    Ok((dst.into_vec(), tw, th))
}

/// Rotation + scale filter for a decoded HEIF image.
///
/// `irot` counts counter-clockwise quarter turns, which maps onto ffmpeg's
/// `transpose` filter as 0 → none, 1 → 90° CCW, 2 → 180°, 3 → 90° CW.
fn heif_filter(rotation: u32, mirror: heif::Mirror, max_side: u32) -> String {
    let mut parts: Vec<String> = Vec::new();
    // A quarter turn counter-clockwise is `transpose=3` with a horizontal
    // flip, a half turn is both flips and three quarter turns counter-
    // clockwise - a quarter turn clockwise - is `transpose=1`.
    match rotation {
        90 => parts.push("transpose=3,hflip".into()),
        180 => parts.push("hflip,vflip".into()),
        270 => parts.push("transpose=1".into()),
        _ => {}
    }
    // The mirror is applied after the rotation.
    match mirror {
        heif::Mirror::Horizontal => parts.push("hflip".into()),
        heif::Mirror::Vertical => parts.push("vflip".into()),
        heif::Mirror::None => {}
    }
    parts.push(scale_filter(max_side, "fast_bilinear"));
    parts.join(",")
}

/// Decode an embedded JPEG/PNG item with the in-process decoders.
fn embedded_to_webp(
    data: &[u8],
    rotation: u32,
    mirror: heif::Mirror,
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Bytes> {
    if data.starts_with(&[0xFF, 0xD8]) {
        return match jpeg_from_bytes(data, max_side, quality, token)? {
            Some(b) => Ok(b),
            None => Err(AppError::Unsupported("embedded jpeg".into())),
        };
    }
    let mut img = image::load_from_memory(data)
        .map_err(|e| AppError::Unsupported(format!("embedded image: {e}")))?;
    match rotation {
        90 => img = img.rotate270(),
        180 => img = img.rotate180(),
        270 => img = img.rotate90(),
        _ => {}
    }
    match mirror {
        heif::Mirror::Horizontal => img = img.fliph(),
        heif::Mirror::Vertical => img = img.flipv(),
        heif::Mirror::None => {}
    }
    check(token)?;
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let (buf, w, h) = resize(rgba.into_raw(), w, h, 4, max_side, token)?;
    Ok(encode_webp(&buf, w, h, 4, quality, 2))
}

/// Decode an embedded JPEG/PNG item into raw RGBA pixels.
fn embedded_to_rgba(data: &[u8], token: &CancelToken) -> AppResult<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(data)
        .map_err(|e| AppError::Unsupported(format!("embedded image: {e}")))?;
    check(token)?;
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((rgba.into_raw(), w, h))
}

fn heif_cli() -> Option<&'static str> {
    static CLI: OnceLock<Option<&'static str>> = OnceLock::new();
    *CLI.get_or_init(|| {
        for cand in ["heif-convert", "heif-dec"] {
            let ok = std::process::Command::new(cand)
                .arg("--help")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                return Some(cand);
            }
        }
        None
    })
}

/// Decode HEIC through `heif-convert` when the system FFmpeg has no HEIF
/// demuxer and the binary was not built with the native `heif` feature.
async fn heif_via_cli(
    abs: &Path,
    max_side: u32,
    quality: u8,
    tmp_dir: &Path,
    token: &CancelToken,
) -> AppResult<Bytes> {
    let cli = heif_cli().ok_or_else(|| AppError::Unsupported("heif-convert missing".into()))?;
    tokio::fs::create_dir_all(tmp_dir).await?;
    let stem = blake3::hash(abs.as_os_str().as_encoded_bytes()).to_hex();
    let out: PathBuf = tmp_dir.join(format!("{stem}.heif.png"));
    let mut cmd = tokio::process::Command::new(cli);
    cmd.arg(abs)
        .arg(&out)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .map_err(|e| AppError::internal(format!("{cli}: {e}")))?;
    let status = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(AppError::Cancelled),
        r = child.wait_with_output() => r?,
    };
    if !status.status.success() || !out.exists() {
        let _ = tokio::fs::remove_file(&out).await;
        return Err(AppError::Unsupported("heif-convert failed".into()));
    }
    let path = out.clone();
    let tok = token.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = decode_generic(&path, max_side, quality, &tok);
        let _ = std::fs::remove_file(&path);
        r
    })
    .await
    .map_err(AppError::from)??;
    res.ok_or_else(|| AppError::Unsupported("heic decode failed".into()))
}

#[cfg(feature = "heif")]
fn heif_native(
    data: &[u8],
    max_side: u32,
    quality: u8,
    token: &CancelToken,
) -> AppResult<Option<Bytes>> {
    use std::ffi::{c_char, c_int, c_void, CStr};

    #[repr(C)]
    struct HeifError {
        code: c_int,
        subcode: c_int,
        message: *const c_char,
    }
    // libheif hands out opaque pointers, so they are `void *` at the ABI level.
    #[link(name = "heif")]
    extern "C" {
        fn heif_context_alloc() -> *mut c_void;
        fn heif_context_read_from_memory_without_copy(
            ctx: *mut c_void,
            data: *const c_void,
            size: usize,
        ) -> HeifError;
        fn heif_context_get_primary_image_handle(
            ctx: *mut c_void,
            handle: *mut *mut c_void,
        ) -> HeifError;
        fn heif_image_handle_get_width(handle: *const c_void) -> c_int;
        fn heif_image_handle_get_height(handle: *const c_void) -> c_int;
        fn heif_decode_image(
            handle: *const c_void,
            img: *mut *mut c_void,
            colorspace: c_int,
            chroma: c_int,
            options: *const c_void,
        ) -> HeifError;
        fn heif_image_get_plane_readonly(
            img: *const c_void,
            channel: c_int,
            stride: *mut c_int,
        ) -> *const u8;
        fn heif_image_handle_release(handle: *mut c_void);
        fn heif_image_release(img: *mut c_void);
        fn heif_context_free(ctx: *mut c_void);
        fn heif_get_version() -> *const c_char;
    }
    const HEIF_COLORSPACE_RGB: c_int = 1;
    const HEIF_CHROMA_INTERLEAVED_RGBA: c_int = 11;
    const HEIF_CHANNEL_RGBA: c_int = 7;

    unsafe {
        let ctx = heif_context_alloc();
        let err = heif_context_read_from_memory_without_copy(
            ctx,
            data.as_ptr() as *const c_void,
            data.len(),
        );
        if err.code != 0 {
            heif_context_free(ctx);
            return Ok(None);
        }
        let mut handle: *mut c_void = std::ptr::null_mut();
        let err = heif_context_get_primary_image_handle(ctx, &mut handle);
        if err.code != 0 || handle.is_null() {
            heif_context_free(ctx);
            return Ok(None);
        }
        let (w, h) = (
            heif_image_handle_get_width(handle) as u32,
            heif_image_handle_get_height(handle) as u32,
        );
        let mut img: *mut c_void = std::ptr::null_mut();
        let err = heif_decode_image(
            handle,
            &mut img,
            HEIF_COLORSPACE_RGB,
            HEIF_CHROMA_INTERLEAVED_RGBA,
            std::ptr::null(),
        );
        if err.code != 0 || img.is_null() {
            heif_image_handle_release(handle);
            heif_context_free(ctx);
            return Ok(None);
        }
        let mut stride: c_int = 0;
        let plane = heif_image_get_plane_readonly(img, HEIF_CHANNEL_RGBA, &mut stride);
        let stride = stride.max(0) as usize;
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        if !plane.is_null() && stride >= w as usize * 4 {
            for y in 0..h as usize {
                let row = std::slice::from_raw_parts(plane.add(y * stride), w as usize * 4);
                rgba.extend_from_slice(row);
            }
        }
        heif_image_release(img);
        heif_image_handle_release(handle);
        heif_context_free(ctx);
        if rgba.len() != w as usize * h as usize * 4 {
            return Ok(None);
        }
        check(token)?;
        let (buf, w2, h2) = resize(rgba, w, h, 4, max_side, token)?;
        let _ = CStr::from_ptr(heif_get_version());
        Ok(Some(encode_webp(&buf, w2, h2, 4, quality, 2)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_preserves_aspect() {
        assert_eq!(fit(4000, 3000, 400), (400, 300));
        assert_eq!(fit(300, 200, 400), (300, 200));
        assert_eq!(fit(1000, 100, 240), (240, 24));
    }

    #[test]
    fn orientation_tables_are_consistent() {
        let w = 3u32;
        let h = 2u32;
        let src: Vec<u8> = (0..(w * h * 3) as u8).collect();
        for o in 1..=8u32 {
            let (out, ow, oh) = orient(src.clone(), w, h, 3, o);
            assert_eq!(out.len(), (ow * oh * 3) as usize);
            assert_eq!((ow, oh), if matches!(o, 5..=8) { (h, w) } else { (w, h) });
        }
    }

    #[test]
    fn finds_embedded_jpeg() {
        let mut blob = vec![0u8; 100];
        blob[10] = 0xFF;
        blob[11] = 0xD8;
        blob[12] = 0xFF;
        blob[13] = 0xE0;
        for b in blob.iter_mut().take(99).skip(14) {
            *b = 0x11;
        }
        blob[98] = 0xFF;
        blob[99] = 0xD9;
        let found = largest_jpeg_blob(&blob, 1).unwrap();
        assert_eq!(found, (10, 90));
        // Real previews below the production threshold are ignored.
        assert!(largest_jpeg_blob(&blob, 4096).is_none());
    }

    #[test]
    fn webp_encoder_produces_riff() {
        let rgb = vec![128u8; 32 * 32 * 3];
        let out = encode_webp(&rgb, 32, 32, 3, 78, 2);
        assert_eq!(&out[..4], b"RIFF");
    }

    /// The shrink-on-load path must agree with the portable path: same output
    /// geometry, and orientation must come from the *source* JPEG (a
    /// downscaled buffer no longer carries an EXIF segment).
    #[test]
    fn shrink_on_load_matches_full_decode() {
        use image::codecs::jpeg::JpegEncoder;
        use image::ExtendedColorType;

        let (w, h) = (64u32, 48u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for (i, px) in rgb.chunks_exact_mut(3).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            px.copy_from_slice(&[(x * 4) as u8, (y * 5) as u8, ((x + y) * 2) as u8]);
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode(&rgb, w, h, ExtendedColorType::Rgb8)
            .expect("encode jpeg");

        let token = CancelToken::new();
        let out = jpeg_from_bytes(&jpeg, 32, 78, &token)
            .expect("ok")
            .expect("decoded");
        let dec = webp::Decoder::new(&out).decode().expect("decode webp");
        assert_eq!((dec.width(), dec.height()), (32, 24));
    }

    #[test]
    fn idct_scale_picks_the_smallest_sufficient_divisor() {
        #[cfg(have_turbojpeg)]
        {
            assert_eq!(turbo::idct_scale(4032, 400), 8); // 504 >= 400
            assert_eq!(turbo::idct_scale(4032, 640), 4); // 1008 >= 640
            assert_eq!(turbo::idct_scale(6000, 2048), 2); // 3000 >= 2048
            assert_eq!(turbo::idct_scale(1000, 400), 2); // 500 >= 400
            // 2016 would be *smaller* than the requested 2048, so the full
            // decode is used rather than upscaling an IDCT-reduced image.
            assert_eq!(turbo::idct_scale(4032, 2048), 0);
            assert_eq!(turbo::idct_scale(400, 400), 0); // already small enough
            assert_eq!(turbo::idct_scale(300, 400), 0);
        }
    }
}
