//! Operator and group-admin gifts, and the receiving group's accept, dismiss, and remove.
use super::*;
use crate::platform::gifts::{Choice, Gift};

pub(super) fn routes() -> Router<Platform> {
    Router::new()
        .route("/api/operator/gifts", get(operator_list).post(create))
        .route("/api/operator/gifts/{id}", delete(withdraw))
        .route("/api/admin/gifts", get(admin_list).post(admin_create))
        .route("/api/admin/gifts/{id}", delete(admin_withdraw))
        .route("/api/admin/gifts/{id}/accept", post(accept))
        .route("/api/admin/gifts/{id}/dismiss", post(dismiss))
        .route("/api/admin/gifts/{id}/remove", post(remove))
        .layer(DefaultBodyLimit::max(4096))
}

fn enabled(p: &Platform) -> Result<()> {
    ensure!(
        p.config().controller.gifts,
        fault(409, "Enable controller.gifts first.")
    );
    Ok(())
}

fn known_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        fault(404, "Gift not found.")
    );
    Ok(())
}

fn title(data: &platform::Data, app: &str) -> String {
    let Some(active) = data.apps.get(app) else {
        return String::new();
    };
    let Some(build) = data.builds.get(&build_key(app, &active.build)) else {
        return String::new();
    };
    metadata::title(data, app, &build.manifest.title).to_owned()
}

fn unavailable<'a>(data: &'a platform::Data, app: &str) -> Option<&'a str> {
    let active = data.apps.get(app)?;
    data.builds
        .get(&build_key(app, &active.build))?
        .visit_unavailable()
}

pub(super) fn pending_for(data: &platform::Data, group: &str) -> Vec<Value> {
    data.incoming_gifts(group)
        .into_iter()
        .filter(|row| row.choice.is_none())
        .map(|row| {
            json!({
                "id": row.id,
                "title": title(data, &row.gift.app),
                "unavailable": unavailable(data, &row.gift.app),
            })
        })
        .collect()
}

fn admin_rows(data: &platform::Data, group: &str) -> Vec<Value> {
    data.incoming_gifts(group)
        .into_iter()
        .filter(|row| !matches!(row.choice, Some(Choice::Dismissed)))
        .map(|row| {
            json!({
                "id": row.id,
                "title": title(data, &row.gift.app),
                "status": if matches!(row.choice, Some(Choice::Accepted { .. })) { "accepted" } else { "pending" },
                "unavailable": unavailable(data, &row.gift.app),
            })
        })
        .collect()
}

async fn operator_list(State(p): State<Platform>, h: HeaderMap) -> Answer {
    p.operator(&h, false).await?;
    let d = p.db.catalog()?;
    let games: Vec<_> = d
        .apps
        .iter()
        .filter(|(_, game)| game.listed)
        .map(|(id, game)| {
            json!({
                "id": id,
                "group": d.groups.app(id),
                "title": title(&d, id),
                "unavailable": d.builds.get(&build_key(id, &game.build)).and_then(|build| build.visit_unavailable()),
            })
        })
        .collect();
    let gifts: Vec<_> = d
        .gifts
        .gifts
        .iter()
        .filter(|(_, gift)| !gift.withdrawn && d.apps.contains_key(&gift.app))
        .map(|(id, gift)| {
            let decided = d.gifts.state.get(id);
            let matching = |kind: &str| {
                d.groups
                    .names
                    .keys()
                    .filter(|group| d.groups.app(&gift.app) != group.as_str())
                    .filter(|group| {
                        let choice = decided.and_then(|rows| rows.get(*group));
                        match kind {
                            "accepted" => matches!(choice, Some(Choice::Accepted { .. })),
                            "dismissed" => matches!(choice, Some(Choice::Dismissed)),
                            _ => choice.is_none(),
                        }
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            };
            json!({
                "id": id,
                "app": gift.app,
                "title": title(&d, &gift.app),
                "source_group": d.groups.app(&gift.app),
                "created": gift.created,
                "accepted": matching("accepted"),
                "dismissed": matching("dismissed"),
                "pending": matching("pending"),
            })
        })
        .collect();
    Ok(reply(json!({
        "enabled": p.config().controller.gifts,
        "groups": d.groups.names,
        "games": games,
        "gifts": gifts,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    app: String,
}

/// Operator, or an admin of the group that owns the game. A gifted copy stays
/// owned by the source group, so the receiving group cannot gift it onward.
fn can_manage_source(data: &platform::Data, email: &str, app: &str) -> Result<()> {
    if data.operator(email) {
        return Ok(());
    }
    ensure!(
        data.members.get(email).is_some_and(|member| member.admin)
            && data.groups.member(email) == data.groups.app(app),
        fault(403, "An admin of this game's group is required.")
    );
    Ok(())
}

fn offer(data: &mut platform::Data, actor: &str, app: &str, id: &str) -> Result<()> {
    let game = data
        .apps
        .get(app)
        .ok_or_else(|| fault(404, "Game not found."))?;
    can_manage_source(data, actor, app)?;
    ensure!(
        game.listed,
        fault(422, "Publish the game before gifting it.")
    );
    let build = data
        .builds
        .get(&build_key(app, &game.build))
        .ok_or_else(|| fault(404, "Game not found."))?;
    if let Some(reason) = build.visit_unavailable() {
        return Err(fault(422, reason));
    }
    ensure!(
        !data
            .gifts
            .gifts
            .values()
            .any(|gift| gift.app == app && !gift.withdrawn),
        fault(
            409,
            "This game is already gifted. Withdraw it before gifting again."
        )
    );
    data.gifts.gifts.insert(
        id.to_owned(),
        Gift {
            app: app.to_owned(),
            by: actor.to_owned(),
            created: now(),
            withdrawn: false,
        },
    );
    Ok(())
}

fn withdraw_one(data: &mut platform::Data, actor: &str, id: &str) -> Result<()> {
    let app = data
        .gifts
        .gifts
        .get(id)
        .ok_or_else(|| fault(404, "Gift not found."))?
        .app
        .clone();
    can_manage_source(data, actor, &app)?;
    data.gifts
        .gifts
        .get_mut(id)
        .ok_or_else(|| fault(404, "Gift not found."))?
        .withdrawn = true;
    Ok(())
}

async fn grant(p: &Platform, actor: String, app: &str) -> Result<String> {
    enabled(p)?;
    let id = secret()[..32].to_owned();
    p.db.edit(|d| offer(d, &actor, app, &id))?;
    Ok(id)
}

async fn end_gift(p: &Platform, actor: String, id: String) -> Result<()> {
    enabled(p)?;
    known_id(&id)?;
    p.db.edit(|d| withdraw_one(d, &actor, &id))?;
    p.expire_visits()?;
    Ok(())
}

async fn create(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Create>) -> Answer {
    let actor = p.operator(&h, true).await?;
    let id = grant(&p, actor, &body.app).await?;
    Ok(reply(json!({"id": id})))
}

async fn admin_create(State(p): State<Platform>, h: HeaderMap, Json(body): Json<Create>) -> Answer {
    let actor = p.admin(&h, true).await?;
    let id = grant(&p, actor, &body.app).await?;
    Ok(reply(json!({"id": id})))
}

async fn withdraw(State(p): State<Platform>, Path(id): Path<String>, h: HeaderMap) -> Answer {
    let actor = p.operator(&h, true).await?;
    end_gift(&p, actor, id).await?;
    Ok(reply(json!({"ok": true})))
}

async fn admin_withdraw(State(p): State<Platform>, Path(id): Path<String>, h: HeaderMap) -> Answer {
    let actor = p.admin(&h, true).await?;
    end_gift(&p, actor, id).await?;
    Ok(reply(json!({"ok": true})))
}

fn outgoing_rows(data: &platform::Data, group: &str) -> Vec<Value> {
    let mut rows: Vec<_> = data
        .gifts
        .gifts
        .iter()
        .filter(|(_, gift)| {
            !gift.withdrawn
                && data.groups.app(&gift.app) == group
                && data.apps.contains_key(&gift.app)
        })
        .map(|(id, gift)| {
            json!({
                "id": id,
                "app": gift.app,
                "title": title(data, &gift.app),
            })
        })
        .collect();
    rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    rows
}

async fn admin_list(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let actor = p.admin(&h, false).await?;
    let (group, _) = p.group_view(&h, &actor)?;
    let data = p.db.catalog()?;
    Ok(reply(json!({
        "enabled": p.config().controller.gifts,
        "gifts": admin_rows(&data, &group),
        "outgoing": outgoing_rows(&data, &group),
    })))
}

fn recipient<'a>(data: &'a mut platform::Data, id: &str, group: &str) -> Result<&'a mut Gift> {
    let gift = data
        .gifts
        .gifts
        .get_mut(id)
        .ok_or_else(|| fault(404, "Gift not found."))?;
    ensure!(!gift.withdrawn, fault(404, "That gift was withdrawn."));
    ensure!(
        data.groups.app(&gift.app) != group,
        fault(404, "This game already belongs to your group.")
    );
    ensure!(
        data.apps.get(&gift.app).is_some_and(|game| game.listed),
        fault(404, "This game is not available.")
    );
    Ok(gift)
}

async fn accept(State(p): State<Platform>, Path(id): Path<String>, h: HeaderMap) -> Answer {
    let actor = p.admin(&h, true).await?;
    enabled(&p)?;
    known_id(&id)?;
    let (group, _) = p.group_view(&h, &actor)?;
    let guard = p.publishing.lock().unwrap();
    p.db.edit(|d| {
        let app = {
            let gift = recipient(d, &id, &group)?;
            gift.app.clone()
        };
        match d.gifts.state.get(&id).and_then(|rows| rows.get(&group)) {
            Some(Choice::Dismissed) => {
                return Err(fault(409, "This gift was dismissed."));
            }
            Some(Choice::Accepted { .. }) | None => {}
        }
        let build_id = d
            .apps
            .get(&app)
            .ok_or_else(|| fault(404, "Game not found."))?
            .build
            .clone();
        if let Some(reason) = d
            .builds
            .get(&build_key(&app, &build_id))
            .and_then(|build| build.visit_unavailable())
        {
            return Err(fault(422, reason));
        }
        d.ensure_deployment(&app, &group)?;
        d.gifts.state.entry(id.clone()).or_default().insert(
            group.clone(),
            Choice::Accepted {
                at: now(),
                by: actor.clone(),
            },
        );
        Ok(())
    })?;
    drop(guard);
    p.reconcile_publications()?;
    Ok(reply(json!({"ok": true})))
}

async fn dismiss(State(p): State<Platform>, Path(id): Path<String>, h: HeaderMap) -> Answer {
    let actor = p.admin(&h, true).await?;
    enabled(&p)?;
    known_id(&id)?;
    let (group, _) = p.group_view(&h, &actor)?;
    p.db.edit(|d| {
        recipient(d, &id, &group)?;
        match d
            .gifts
            .state
            .get(&id)
            .and_then(|rows| rows.get(&group))
            .cloned()
        {
            Some(Choice::Accepted { .. }) => {
                return Err(fault(
                    409,
                    "Remove an accepted gift instead of dismissing it.",
                ));
            }
            Some(Choice::Dismissed) | None => {}
        }
        d.gifts
            .state
            .entry(id)
            .or_default()
            .insert(group, Choice::Dismissed);
        Ok(())
    })?;
    Ok(reply(json!({"ok": true})))
}

async fn remove(State(p): State<Platform>, Path(id): Path<String>, h: HeaderMap) -> Answer {
    let actor = p.admin(&h, true).await?;
    enabled(&p)?;
    known_id(&id)?;
    let (group, _) = p.group_view(&h, &actor)?;
    p.db.edit(|d| {
        recipient(d, &id, &group)?;
        let accepted = matches!(
            d.gifts.state.get(&id).and_then(|rows| rows.get(&group)),
            Some(Choice::Accepted { .. })
        );
        ensure!(accepted, fault(409, "Accept the gift before removing it."));
        d.gifts
            .state
            .entry(id)
            .or_default()
            .insert(group, Choice::Dismissed);
        Ok(())
    })?;
    p.expire_visits()?;
    Ok(reply(json!({"ok": true})))
}
