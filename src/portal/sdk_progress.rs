use super::*;
use crate::platform::progress::{Operation, Source};
use crate::sdk_contract::catalog::Features;
use std::io::Cursor;

pub(super) fn routes() -> Router<Platform> {
    Router::new()
        .route("/achievements/v1/earned", get(list).put(report))
        .route("/bests/v1/{metric}", get(read_best).put(best))
        .route("/lifecycle/v1/{phase}", put(mark))
        .layer(DefaultBodyLimit::max(8192))
}

fn run(p: Platform, h: HeaderMap, op: Operation) -> Answer {
    if !matches!(op, Operation::Earned | Operation::ReadBest(_)) || h.contains_key("origin") {
        p.origin(&h, host(&h))?;
    }
    let token = game_token(&h)
        .ok_or_else(|| platform::denied(None, 401, platform::LaunchEnd::MissingToken))?;
    Ok(reply(p.db.progress(
        crate::platform::progress::Request::Game {
            token_hash: &hash(token),
            host: host(&h),
            op,
        },
        p.config().controller.sdk_records_enabled(),
    )?))
}

async fn list(State(p): State<Platform>, h: HeaderMap) -> Answer {
    run(p, h, Operation::Earned)
}
async fn mark(State(p): State<Platform>, h: HeaderMap, Path(phase): Path<String>) -> Answer {
    run(p, h, Operation::Mark(phase))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Awards {
    ids: Vec<String>,
    source: Source,
}
async fn report(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Awards>) -> Answer {
    run(p, h, Operation::Report(body.ids, body.source))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Best {
    value: i64,
    rules: u32,
    source: Source,
}
async fn read_best(State(p): State<Platform>, h: HeaderMap, Path(metric): Path<String>) -> Answer {
    run(p, h, Operation::ReadBest(metric))
}
async fn best(
    State(p): State<Platform>,
    h: HeaderMap,
    Path(metric): Path<String>,
    Json(body): Json<Best>,
) -> Answer {
    run(
        p,
        h,
        Operation::Best(metric, body.value, body.rules, body.source),
    )
}

// The client knows its own award IDs. No spoiler labels or paths in context.
pub(super) fn context(manifest: &Manifest, guest: bool, records: bool, mut caps: Value) -> Value {
    if guest || !manifest.recovery() {
        caps["capabilities"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v != crate::dedicated::RECOVERY);
    }
    let Some(sdk) = manifest.sdk.as_ref().filter(|s| s.target == Some(1)) else {
        return caps;
    };
    caps["status"] = json!("stable");
    let f = &sdk.features;
    let available = caps["capabilities"].as_array_mut().unwrap();
    available.push(json!("lifecycle.v1"));
    if records && !guest {
        if f.awards.is_some() {
            available.push(json!("achievements.v1"));
        }
        if f.bests.is_some() {
            available.push(json!("bests.v1"));
            available.push(json!("bests.read.v1"));
        }
    }
    caps["best_rules"] = json!(
        f.bests()
            .iter()
            .map(|b| (&b.id, b.rules))
            .collect::<BTreeMap<_, _>>()
    );
    caps
}

pub(super) fn icons(root: &std::path::Path, b: &Build) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut result = BTreeMap::new();
    let Some(sdk) = &b.manifest.sdk else {
        return Ok(result);
    };
    let f: &Features = &sdk.features;
    for path in f.awards().iter().filter_map(|a| a.icon.as_ref()) {
        if result.contains_key(path) {
            continue;
        }
        ensure!(
            b.files.get(path).is_some_and(|size| *size <= 65536),
            fault(422, "Missing achievement icon or larger than 64 KiB.")
        );
        let bytes = std::fs::read(root.join(path))?;
        let invalid = || {
            fault(
                422,
                "Use a static WebP achievement icon up to 512 x 512 pixels.",
            )
        };
        let mut decoder =
            image_webp::WebPDecoder::new(Cursor::new(bytes.as_slice())).map_err(|_| invalid())?;
        let (w, h) = decoder.dimensions();
        ensure!(w <= 512 && h <= 512 && !decoder.is_animated(), invalid());
        decoder.set_memory_limit(4 * 1024 * 1024);
        decoder
            .read_image(&mut vec![
                0;
                decoder.output_buffer_size().ok_or_else(invalid)?
            ])
            .map_err(|_| invalid())?;
        result.insert(path.clone(), bytes);
    }
    Ok(result)
}
