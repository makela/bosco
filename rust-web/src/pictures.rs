//! The pictures of the welcome messages. An admin or a promoter adds one in
//! a message's form (`static/admin.js` sends it and puts its Markdown in
//! the text), and it's shown at `/pictures/<id>.jpg`. They are in the
//! database, so its backup has them too, and each is made smaller and
//! lighter first, see `prepare`. One that no text uses goes after a day.

use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use uuid::Uuid;

use crate::{AppState, Result, admin, db, permission::Permission};

/// The largest file taken, as photos from phones are several megabytes;
/// nginx's limit in `nix/module.nix` is a little more
pub const MAX_BYTES: usize = 20 * 1024 * 1024;

/// What the file input offers. Without HEIC in it, an iPhone makes a JPEG
/// of its photo.
pub const ACCEPT: &str = "image/jpeg,image/png,image/webp";

/// The longest side of a saved picture, in pixels: sharp across the page on
/// a phone's or laptop's dense screen
const MAX_SIDE: u32 = 1600;

/// Where photos look as they did and their files are still small
const JPEG_QUALITY: u8 = 85;

/// The widest or highest picture read at all, against a small file that
/// claims to be huge. `Limits` has one for memory too.
const MAX_READ_SIDE: u32 = 16_000;

/// The picture as it's saved, and its content type
#[derive(Debug)]
struct Prepared {
    content: Vec<u8>,
    content_type: &'static str,
}

/// The picture to save of an upload, or why it isn't one: turned upright as
/// the camera tells, at most `MAX_SIDE` pixels wide and high, and written
/// anew, as JPEG, or PNG if it's see-through. Writing it anew also leaves
/// out the camera's details, like where the photo was taken. The type is
/// read from the content: what the browser says isn't trusted.
fn prepare(bytes: &[u8]) -> std::result::Result<Prepared, &'static str> {
    const UNREADABLE: &str = "The picture couldn't be read. Is the file whole?";
    let unreadable = |error: image::ImageError| {
        tracing::warn!("reading an uploaded picture: {error}");
        UNREADABLE
    };
    match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP) => {}
        _ => return Err("The picture must be a JPEG, PNG or WebP file."),
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| unreadable(error.into()))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_READ_SIDE);
    limits.max_image_height = Some(MAX_READ_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let orientation = decoder.orientation().map_err(unreadable)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    picture.apply_orientation(orientation);
    if picture.width() > MAX_SIDE || picture.height() > MAX_SIDE {
        // Keeps the proportions
        picture = picture.resize(MAX_SIDE, MAX_SIDE, FilterType::Lanczos3);
    }
    // Many a PNG could be see-through but isn't, and is lighter as JPEG
    let see_through =
        picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel.0[3] < 255);
    let mut out = Cursor::new(Vec::new());
    let (written, content_type) = if see_through {
        (picture.write_to(&mut out, ImageFormat::Png), "image/png")
    } else {
        let encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
        (picture.to_rgb8().write_with_encoder(encoder), "image/jpeg")
    };
    written.map_err(|error| {
        tracing::error!("writing an uploaded picture anew: {error}");
        "The picture couldn't be saved."
    })?;
    Ok(Prepared {
        content: out.into_inner(),
        content_type,
    })
}

/// The address of a picture, as the texts have it
fn path(id: Uuid, content_type: &str) -> String {
    let extension = if content_type == "image/png" {
        "png"
    } else {
        "jpg"
    };
    format!("/pictures/{id}.{extension}")
}

/// Saves the picture that is the request's body, and answers with its
/// address, or why not, as plain text for the form's script
pub async fn create(State(state): State<Arc<AppState>>, request: Request) -> Result<Response> {
    let (parts, body) = request.into_parts();
    let refuse = |status: StatusCode, why: &'static str| Ok((status, why).into_response());
    // Before the body is read
    let (user, _) = match admin::require_permission(
        &state,
        &parts.headers,
        &parts.uri,
        Permission::ManagePublishedTexts,
    )
    .await?
    {
        Ok(found) => found,
        Err(response) => return Ok(admin::for_script(&response)),
    };
    if state.site.demo {
        return refuse(StatusCode::FORBIDDEN, "The demo takes no pictures.");
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BYTES).await else {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The picture is too big: at most 20 MB.",
        );
    };
    // Takes a moment for a large photo, so not on the server's threads
    let prepared = match tokio::task::spawn_blocking(move || prepare(&bytes)).await {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(why)) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, why),
        Err(error) => {
            tracing::error!("preparing an uploaded picture: {error}");
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The picture couldn't be saved.",
            );
        }
    };
    let id = db::create_picture(&state.db, prepared.content_type, &prepared.content).await?;
    tracing::info!(user = %user.id, picture = %id, "added a picture");
    Ok((StatusCode::CREATED, path(id, prepared.content_type)).into_response())
}

/// A picture, by its id; the extension is only for people. It never
/// changes, so browsers may keep it.
pub async fn show(
    State(state): State<Arc<AppState>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Result<Response> {
    let id = file.split('.').next().unwrap_or_default();
    let picture = match Uuid::parse_str(id) {
        Ok(id) => db::picture(&state.db, id).await?,
        Err(_) => None,
    };
    let Some((content_type, content)) = picture else {
        return Ok(crate::not_found(State(state), headers).await);
    };
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CACHE_CONTROL,
                "public, max-age=31536000, immutable".to_string(),
            ),
        ],
        Body::from(content),
    )
        .into_response())
}

/// Once an hour, deletes the pictures no text has used for a day: those
/// never saved in one, or taken out of them all
pub async fn clean_up(db: sqlx::PgPool) {
    let mut hourly = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
    loop {
        hourly.tick().await;
        match db::delete_unused_pictures(&db).await {
            Ok(0) => {}
            Ok(count) => tracing::info!("deleted {count} unused pictures"),
            Err(error) => tracing::error!("deleting unused pictures: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn jpeg(width: u32, height: u32, exif: Option<Vec<u8>>) -> image::ImageResult<Vec<u8>> {
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut out, 90);
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif).unwrap();
        }
        let photo = RgbImage::from_pixel(width, height, Rgb([200, 120, 40]));
        encoder.encode_image(&photo)?;
        Ok(out)
    }

    fn png(pixel: Rgba<u8>) -> image::ImageResult<Vec<u8>> {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::from_pixel(20, 10, pixel).write_to(&mut out, ImageFormat::Png)?;
        Ok(out.into_inner())
    }

    fn size(prepared: &Prepared) -> image::ImageResult<(u32, u32)> {
        let picture = image::load_from_memory(&prepared.content)?;
        Ok((picture.width(), picture.height()))
    }

    #[test]
    fn big_photos_are_made_smaller_in_proportion() -> TestResult {
        let big = prepare(&jpeg(4000, 3000, None)?)?;
        assert_eq!(big.content_type, "image/jpeg");
        assert_eq!(size(&big)?, (1600, 1200));
        assert_eq!(size(&prepare(&jpeg(800, 600, None)?)?)?, (800, 600));
        Ok(())
    }

    /// A phone's photo: to be turned a quarter, and with a place
    #[test]
    fn photos_are_turned_upright_without_the_cameras_details() -> TestResult {
        let mut exif = b"II*\0\x08\0\0\0\x02\0".to_vec();
        exif.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        exif.extend_from_slice(&[0x25, 0x88, 4, 0, 1, 0, 0, 0, 38, 0, 0, 0]);
        exif.extend_from_slice(&[0, 0, 0, 0, 1, 0]);
        exif.extend_from_slice(&[1, 0, 2, 0, 2, 0, 0, 0, b'N', 0, 0, 0, 0, 0, 0, 0]);
        let photo = jpeg(400, 200, Some(exif))?;
        let has_exif = |bytes: &[u8]| bytes.windows(4).any(|w| w == b"Exif");
        assert!(has_exif(&photo));
        let prepared = prepare(&photo)?;
        assert_eq!(size(&prepared)?, (200, 400));
        assert!(!has_exif(&prepared.content));
        Ok(())
    }

    #[test]
    fn only_see_through_pictures_stay_png() -> TestResult {
        let clear = prepare(&png(Rgba([0, 90, 0, 100]))?)?;
        assert_eq!(clear.content_type, "image/png");
        let solid = prepare(&png(Rgba([0, 90, 0, 255]))?)?;
        assert_eq!(solid.content_type, "image/jpeg");
        Ok(())
    }

    #[test]
    fn other_files_are_refused() -> TestResult {
        for other in [&b"<svg onload=alert(1)>"[..], b"GIF89a", b""] {
            assert!(prepare(other).unwrap_err().contains("must be a JPEG"));
        }
        let half = &jpeg(400, 200, None)?[..60];
        assert!(prepare(half).unwrap_err().contains("couldn't be read"));
        Ok(())
    }
}
