use super::*;
use anyhow::Context;
pub(super) const INSPECT: &str = "x-infuser-inspect-group";
pub(super) const VISIT: &str = "x-infuser-visit";

impl Platform {
    pub(super) fn group_view(&self, h: &HeaderMap, email: &str) -> Result<(String, bool)> {
        let d = self.db.catalog()?;
        view(&d, h, email)
    }
    pub(super) fn visible_app(&self, h: &HeaderMap, email: &str, app: &str) -> Result<()> {
        let d = self.db.catalog()?;
        let (group, inspecting) = view(&d, h, email)?;
        ensure!(
            visible(&d, email, app, &group, inspecting, now()),
            fault(404, "Game not found.")
        );
        Ok(())
    }
    pub(super) async fn operator(&self, h: &HeaderMap, write: bool) -> Result<String> {
        let email = self.member(h, write).await?;
        ensure!(
            self.db.catalog()?.operator(&email),
            fault(403, "Operator access required.")
        );
        Ok(email)
    }
}
pub(super) fn view(d: &platform::Data, h: &HeaderMap, email: &str) -> Result<(String, bool)> {
    if let Some(value) = h.get(VISIT) {
        ensure!(
            !h.contains_key(INSPECT) && h.get_all(VISIT).iter().count() == 1,
            fault(400, "Choose one play context.")
        );
        let id = value.to_str().map_err(|_| fault(400, "Invalid visit."))?;
        let visit = d
            .visit_access(id, email, now())
            .ok_or_else(|| fault(403, "This visit has ended or is unavailable."))?;
        return Ok((visit.host.clone(), false));
    }
    let Some(value) = h.get(INSPECT) else {
        return Ok((d.groups.member(email).into(), false));
    };
    ensure!(
        h.get_all(INSPECT).iter().count() == 1 && d.operator(email),
        fault(403, "Operator inspection is unavailable.")
    );
    let group = value.to_str().map_err(|_| fault(400, "Invalid group."))?;
    ensure!(
        d.groups.names.contains_key(group),
        fault(404, "Group not found.")
    );
    Ok((group.into(), true))
}

pub(super) fn visible(
    d: &platform::Data,
    email: &str,
    app: &str,
    group: &str,
    inspecting: bool,
    time: u64,
) -> bool {
    let owned = d.groups.app(app) == group;
    let entitled = d.deployment_entitled(group, app, time);
    let home = d.groups.member(email) == group;
    // A gift is for this group's members. Visitors keep seeing visit games only.
    // An unlisted source stays hidden for a gift, including during inspection.
    let gift = matches!(entitled, Some(platform::gifts::Entitlement::Gift { .. }));
    let shown = match entitled {
        Some(platform::gifts::Entitlement::Visit { .. }) => true,
        Some(platform::gifts::Entitlement::Gift { .. }) => home || inspecting,
        None => owned,
    };
    shown
        && d.apps.get(app).is_some_and(|game| {
            // A brand-new beta is visible only to its uploader. An update beta
            // does not reveal a live game an admin has hidden.
            let uploader = matches!(d.beta_kind(app), platform::BetaKind::New)
                && owned
                && home
                && d.beta_owner(app, email);
            game.listed
                || uploader
                || (!gift
                    && !matches!(d.beta_kind(app), platform::BetaKind::New)
                    && (inspecting || (owned && home && d.members[email].admin)))
        })
}

/// Home member who may open a game that is not listed.
/// A new beta opens only for its uploader. Any other unlisted game opens for a group admin.
pub(super) fn opens_unlisted(d: &platform::Data, email: &str, app: &str) -> bool {
    if d.groups.member(email) != d.groups.app(app) {
        return false;
    }
    match d.beta_kind(app) {
        platform::BetaKind::New => d.beta_owner(app, email),
        platform::BetaKind::Update | platform::BetaKind::None => {
            d.members.get(email).is_some_and(|member| member.admin)
        }
    }
}

/// Visit id to record on a launch. Gift play by a member of the receiving
/// group carries no visit. Visitors still need the visit that covers the game.
pub(super) fn play_visit(
    d: &platform::Data,
    email: &str,
    group: &str,
    app: &str,
    time: u64,
) -> Result<Option<String>> {
    let borrowed = d.groups.app(app) != group;
    let away = d.groups.member(email) != group;
    match d.deployment_entitled(group, app, time) {
        Some(platform::gifts::Entitlement::Visit { id }) => {
            d.visit_access(id, email, time)
                .ok_or_else(|| fault(403, "Visit access ended."))?;
            Ok(Some(id.to_owned()))
        }
        Some(platform::gifts::Entitlement::Gift { .. }) if !away => Ok(None),
        _ if !borrowed && !away => Ok(None),
        _ => {
            let (id, _) = d
                .active_visit(group, time)
                .filter(|(id, visit)| {
                    d.visit_access(id, email, time).is_some()
                        && (!borrowed || visit.games.contains(app))
                })
                .ok_or_else(|| fault(403, "Visit access ended."))?;
            Ok(Some(id.clone()))
        }
    }
}
pub(super) fn routes() -> Router<Platform> {
    Router::new()
        .route("/api/operator/groups", get(list).post(create))
        .route("/api/operator/groups/{id}", put(rename))
        .route("/api/operator/health", get(health))
        .route(
            "/api/operator/update",
            get(update_status).post(authorize_update),
        )
        .route("/api/operator/update/notice", post(dismiss_notice))
        .layer(DefaultBodyLimit::max(4096))
}
async fn update_status(State(p): State<Platform>, h: HeaderMap) -> Answer {
    p.operator(&h, false).await?;
    let record = p.controller.deployment.read();
    let mut activity = crate::update_admission::describe(&p)?;
    if record
        .report
        .as_ref()
        .is_some_and(|report| report.maintenance_blocked)
        && !activity.iter().any(|item| item.kind == "maintenance")
    {
        activity.insert(0, crate::update_admission::host_job());
    }
    let publishing = activity
        .iter()
        .any(|item| item.holds && matches!(item.kind, "publishing" | "packaging"));
    let mut reasons: Vec<String> = activity
        .iter()
        .filter(|item| item.holds)
        .map(|item| item.summary.clone())
        .collect();
    let stale = now().saturating_sub(record.checked_at) >= 180;
    if stale {
        reasons.insert(0, "Waiting for a fresh update check".into());
    }
    let (family, internal) = crate::changelog::notes();
    let (notice, outcomes) = crate::deploy_outcomes::view(&p.config().controller.state_dir);
    Ok(reply(
        json!({"configured":record.report.is_some(),"current_build":crate::BUILD_SHA,"current_built_at":crate::build_timestamp(),
        "release_built_at":record.release_built_at,"publishing":publishing,
        "available":record.available(),"available_since":record.available_since,"checked_at":record.checked_at,
        "report":record.report,"stale":stale,"reasons":reasons,"activity":activity,
        "host":crate::update_admission::host_panel(&p, &record)?,
        "authorized_until":record.grant.filter(|g|g.expires>now() && g.current_build==crate::BUILD_SHA).map(|g|g.expires),
        "changelog":{"family":family,"internal":internal},
        "rollback_notice":notice.as_ref().map(|item| json!({"release":item.release,"at":item.at,"reason":item.reason})),
        "outcomes":outcomes.iter().map(|item| json!({"release":item.release,"at":item.at,"result":item.result,"reason":item.reason})).collect::<Vec<_>>()}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeUpdate {
    request_id: String,
    current_build: String,
}
async fn authorize_update(
    State(p): State<Platform>,
    h: HeaderMap,
    Json(body): Json<AuthorizeUpdate>,
) -> Answer {
    let actor = p.operator(&h, true).await?;
    p.controller
        .deployment
        .authorize(&body.request_id, &body.current_build, &actor)?;
    tracing::info!(actor=%actor, "operator authorized one deployment interruption");
    Ok(reply(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DismissNotice {
    release: String,
}
async fn dismiss_notice(
    State(p): State<Platform>,
    h: HeaderMap,
    Json(body): Json<DismissNotice>,
) -> Answer {
    p.operator(&h, true).await?;
    if let Err(error) =
        crate::deploy_outcomes::dismiss(&p.config().controller.state_dir, &body.release)
    {
        if error.to_string().contains("no rollback notice") {
            return Err(fault(404, "That rollback notice is not available.").into());
        }
        return Err(fault(400, "Could not dismiss the notice.").into());
    }
    Ok(reply(json!({"ok": true})))
}
async fn health(State(p): State<Platform>, h: HeaderMap) -> Answer {
    p.operator(&h, false).await?;
    let starts = p.db.sdk_start_counts()?;
    let path = p.config().controller.state_dir.join("host-health.json");
    let report = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<crate::host_health::Report>(&bytes)
            .context("invalid host health report")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(reply(
                json!({"sdk_starts":starts,"configured":false,"voice":p.voice_health()}),
            ));
        }
        Err(error) => return Err(error.into()),
    };
    Ok(reply(
        json!({"sdk_starts":starts,"configured":true,"stale":now().saturating_sub(report.at)>180,"report":report,"voice":p.voice_health()}),
    ))
}
async fn list(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let email = p.operator(&h, false).await?;
    let d = p.db.catalog()?;
    Ok(reply(
        json!({"groups":d.groups.names.iter().map(|(id,name)| json!({"id":id,"name":name,"home":d.groups.member(&email)==id})).collect::<Vec<_>>()}),
    ))
}
fn group_name(raw: &str) -> Result<&str> {
    let name = raw.trim();
    ensure!(
        !name.is_empty()
            && name.chars().count() <= 60
            && !name.chars().any(|c| c.is_control()
                || matches!(c,
                    '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                    '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' |
                    '\u{feff}' | '\u{3164}' | '\u{2800}'
                )),
        fault(422, "Use a group name of 1–60 characters.")
    );
    Ok(name)
}

fn ensure_unique_name(
    groups: &platform::groups::Groups,
    name: &str,
    own_id: Option<&str>,
) -> Result<()> {
    ensure!(
        !groups
            .names
            .iter()
            .any(|(id, other)| Some(id.as_str()) != own_id && unicase::eq(other.trim(), name)),
        fault(409, "Another group already uses that name.")
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    name: String,
}
async fn rename(
    State(p): State<Platform>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Rename>,
) -> Answer {
    let actor = p.operator(&h, true).await?;
    let name = group_name(&body.name)?;
    p.db.edit(|d| {
        ensure!(
            d.groups.names.contains_key(&id),
            fault(404, "Group not found.")
        );
        ensure_unique_name(&d.groups, name, Some(&id))?;
        d.groups.names.insert(id.clone(), name.into());
        Ok(())
    })?;
    tracing::info!(actor=%actor, group=%id, "operator renamed group");
    Ok(reply(json!({"id":id,"name":name})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    admin_email: String,
    admin_name: String,
}
async fn create(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Create>) -> Answer {
    let actor = p.operator(&h, true).await?;
    ensure!(
        p.config().controller.private_groups,
        fault(
            409,
            "Enable private_groups in the host configuration first."
        )
    );
    let name = group_name(&body.name)?;
    let id = format!("group-{}", &secret()[..12]);
    p.db.edit(|d| {
        ensure_unique_name(&d.groups, name, None)?;
        d.groups.names.insert(id.clone(), name.into());
        d.invite_to_group(&id, &body.admin_email, &body.admin_name, true, true)
    })?;
    tracing::info!(actor=%actor, group=%id, "operator created group");
    Ok(reply(json!({"id":id,"name":name})))
}
