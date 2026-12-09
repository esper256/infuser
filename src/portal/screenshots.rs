use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use image_webp::WebPDecoder;
use std::io::Cursor;

const BODY_LIMIT: usize = 9 * 1024 * 1024;
static DECODING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

fn javascript(body: &'static str) -> impl IntoResponse {
    (
        [
            ("content-type", "text/javascript"),
            ("cache-control", "no-cache"),
        ],
        body,
    )
}

pub(super) fn routes() -> Router<Platform> {
    Router::new()
        .route(
            "/_infuser/screenshot-capture.js",
            get(|| async { javascript(include_str!("../../web/screenshot-capture.js")) }),
        )
        .route(
            "/_infuser/screenshot-webp.js",
            get(|| async { javascript(include_str!("../../web/screenshot-webp.js")) }),
        )
        .route(
            "/api/screenshots",
            get(list)
                .post(upload)
                .layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route("/api/screenshots/{id}", get(image))
        .route(
            "/_infuser/screenshots",
            post(capture).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route(
            "/assets/screenshots.js",
            get(|h: HeaderMap| async move {
                conditional::static_asset(
                    &h,
                    "text/javascript",
                    include_bytes!("../../web/screenshots.js"),
                )
            }),
        )
        .route(
            "/assets/screenshot-webp.js",
            get(|h: HeaderMap| async move {
                conditional::static_asset(
                    &h,
                    "text/javascript",
                    include_bytes!("../../web/screenshot-webp.js"),
                )
            }),
        )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    id: String,
    image: String,
    thumbnail: String,
}
fn le_u32(bytes: &[u8]) -> Result<usize> {
    let raw: [u8; 4] = bytes
        .try_into()
        .map_err(|_| fault(422, "Screenshot is incomplete."))?;
    Ok(u32::from_le_bytes(raw) as usize)
}
/// EXIF and XMP can carry phone GPS. ICCP is only a color profile, and the
/// canvas encoder does not need it, so a profile chunk stays allowed.
fn metadata_free(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        fault(422, "Use a WebP screenshot.")
    );
    let riff_size = le_u32(&bytes[4..8])?;
    ensure!(
        riff_size == bytes.len() - 8,
        fault(422, "Screenshot is incomplete.")
    );
    let mut offset = 12usize;
    while offset < bytes.len() {
        ensure!(
            bytes.len() - offset >= 8,
            fault(422, "Screenshot is incomplete.")
        );
        let fourcc = &bytes[offset..offset + 4];
        let size = le_u32(&bytes[offset + 4..offset + 8])?;
        let padded = size
            .checked_add(size & 1)
            .ok_or_else(|| fault(422, "Screenshot is incomplete."))?;
        let payload = offset
            .checked_add(8)
            .ok_or_else(|| fault(422, "Screenshot is incomplete."))?;
        let next = payload
            .checked_add(padded)
            .ok_or_else(|| fault(422, "Screenshot is incomplete."))?;
        ensure!(next <= bytes.len(), fault(422, "Screenshot is incomplete."));
        ensure!(
            fourcc != b"EXIF" && fourcc != b"XMP ",
            fault(422, "Screenshot has metadata. Try again.")
        );
        if fourcc == b"VP8X" {
            // VP8X is a 10-byte header. Bit 2 is XMP and bit 3 is EXIF.
            ensure!(size == 10, fault(422, "Screenshot is incomplete."));
            ensure!(
                bytes[payload] & 0b0000_1100 == 0,
                fault(422, "Screenshot has metadata. Try again.")
            );
        }
        offset = next;
    }
    Ok(())
}
fn decode(encoded: &str, limit: usize, pixels: u64, side: u32) -> Result<(Vec<u8>, u32, u32)> {
    ensure!(
        encoded.len() <= limit * 4 / 3 + 4,
        fault(413, "Screenshot is too large.")
    );
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| fault(422, "Invalid screenshot."))?;
    ensure!(bytes.len() <= limit, fault(413, "Screenshot is too large."));
    metadata_free(&bytes)?;
    let mut decoder =
        WebPDecoder::new(Cursor::new(&bytes)).map_err(|_| fault(422, "Use a WebP screenshot."))?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0
            && h > 0
            && w <= side
            && h <= side
            && u64::from(w) * u64::from(h) <= pixels
            && !decoder.is_animated(),
        fault(422, "Unsupported screenshot dimensions.")
    );
    decoder.set_memory_limit(48 * 1024 * 1024);
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    decoder
        .read_image(&mut vec![0; w as usize * h as usize * channels])
        .map_err(|_| fault(422, "Screenshot is incomplete."))?;
    Ok((bytes, w, h))
}
fn stored_id(owner: &str, marker: &str, body: &Upload) -> Result<String> {
    ensure!(
        body.id.len() == 36 && body.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
        fault(422, "Invalid screenshot ID.")
    );
    // The client supplies a retry nonce, never the stored image's identity.
    // Evicted IDs cannot be reused to replace an old attachment with new pixels.
    Ok(hash(&format!(
        "{}:{}:{}:{}:{}",
        owner,
        marker,
        body.id,
        hash(&body.image),
        hash(&body.thumbnail)
    )))
}
async fn decoded(body: Upload, id: String) -> Result<platform::screenshots::ScreenshotUpload> {
    let permit = DECODING
        .try_acquire()
        .map_err(|_| fault(429, "Another screenshot is saving. Try again shortly."))?;
    tokio::task::spawn_blocking(move || -> Result<_> {
        // Keep decoding bounded even if the requesting browser disconnects.
        let _permit = permit;
        let (image, width, height) = decode(&body.image, 6 * 1024 * 1024, 8_294_400, 4096)?;
        let (thumbnail, _, _) = decode(&body.thumbnail, 96 * 1024, 320 * 320, 320)?;
        Ok(platform::screenshots::ScreenshotUpload {
            id,
            image,
            thumbnail,
            width,
            height,
        })
    })
    .await
    .map_err(anyhow::Error::from)?
}
async fn capture(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Upload>) -> Answer {
    p.origin(&h, host(&h))?;
    let (_, launch) = p.game(&h)?;
    ensure!(
        !p.db.catalog()?.launch_is_beta(&launch),
        fault(
            403,
            "Screenshots from an unpublished beta stay out of the Library."
        )
    );
    let id = stored_id(&launch.email, &launch.app, &body)?;
    let upload = decoded(body, id.clone()).await?;
    // Recheck the live launch after decoding; visits may have ended meanwhile.
    p.game(&h)?;
    p.db.screenshot_store(&launch.email, &launch.app, upload)?;
    Ok(reply(json!({"id":id,"saved":true})))
}
async fn gallery_owner(p: &Platform, h: &HeaderMap) -> Result<String> {
    let owner = p.member(h, false).await?;
    ensure!(
        !h.contains_key(groups::INSPECT),
        fault(403, "Return home to see your screenshots.")
    );
    Ok(owner)
}
async fn upload(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Upload>) -> Answer {
    let owner = gallery_owner(&p, &h).await?;
    p.origin(&h, host(&h))?;
    let id = stored_id(&owner, platform::screenshots::UPLOADED_APP, &body)?;
    let stored = decoded(body, id.clone()).await?;
    // Membership can be disabled while the image decodes.
    let owner = gallery_owner(&p, &h).await?;
    p.db.screenshot_store(&owner, platform::screenshots::UPLOADED_APP, stored)?;
    Ok(reply(json!({"id":id,"saved":true})))
}
async fn list(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let owner = gallery_owner(&p, &h).await?;
    Ok(reply(p.db.screenshot_list(&owner)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageQuery {
    #[serde(default)]
    thumbnail: bool,
    chat: Option<u64>,
    app: Option<String>,
}
async fn image(
    State(p): State<Platform>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ImageQuery>,
) -> Answer {
    let email = p.member(&h, false).await?;
    let (group, inspecting) = p.group_view(&h, &email)?;
    let runtime = if let Some(app) = query.app {
        p.visible_app(&h, &email, &app)?;
        Some(
            p.db.catalog()?
                .deployment_for(&app, &group)
                .ok_or_else(|| fault(404, "Game not found."))?
                .to_owned(),
        )
    } else {
        None
    };
    let etag = format!(
        "\"{id}-{}\"",
        if query.thumbnail { "thumb" } else { "full" }
    );
    let not_modified = conditional::matches(&h, &etag);
    let bytes = p.db.screenshot_image(
        &email,
        &id,
        &group,
        inspecting,
        query.chat,
        runtime.as_deref(),
        query.thumbnail,
        !not_modified,
    )?;
    let mut response = match bytes {
        None => StatusCode::NOT_MODIFIED.into_response(),
        Some(bytes) => {
            reply(json!({"image":format!("data:image/webp;base64,{}",STANDARD.encode(bytes))}))
        }
    };
    conditional::headers(&mut response, &etag);
    Ok(response)
}
