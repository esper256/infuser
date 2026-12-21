//! Private recovery state. All operations run under Platform::publishing.
//! Only the gateway can park an admitted seat. Server reports may shorten
//! the deadline or remove the seat, never create it or extend its life.
use super::*;
use crate::{
    connections::Attempt,
    dedicated::{self as model, Scope},
    store::Phase,
};

#[derive(Default)]
pub(super) struct Registry(BTreeMap<String, Hold>);

struct Hold {
    connection_id: String,
    original: Launch,
    launch_id: String,
    instance: String,
    group: String,
    player: String,
    room: String,
    label: String,
    lease: String,
    until: u64,
    confirmed: bool,
    claim: Option<Claim>,
    pending: Option<String>,
}
struct Claim {
    launch: String,
    value: String,
    until: u64,
}
impl Hold {
    fn matches(&self, data: &platform::Data, l: &Launch, time: u64) -> bool {
        !l.guest
            && l.email == self.original.email
            && l.visit == self.original.visit
            && data
                .launches
                .get(&self.launch_id)
                .is_some_and(|source| data.authorize_launch(&self.launch_id, source, time).is_ok())
            && self.player == data.player_id(&l.email)
            && l.app == self.original.app
            && l.build == self.original.build
            && l.deployment == self.original.deployment
            && self.until > time
            && self.group == data.deployment_group(l.runtime_id())
            && data
                .deployed(l.runtime_id())
                .is_some_and(|a| a.build == l.build)
            && data.launch_allowed(l, time)
            && l.visit
                .as_ref()
                .is_none_or(|id| data.visit_access(id, &l.email, time).is_some())
    }
}

fn expired() -> anyhow::Error {
    model::fault(409, "resume_expired", "That seat is no longer available.")
}

pub(super) fn park(p: &Platform, a: &Attempt, launch: Launch, time: u64) -> Result<()> {
    let identity = &a.identity;
    let Some(seat) = &identity.seat_id else {
        return p.controller.protect_disconnect(a, time);
    };
    let room = a.session.as_ref().ok_or_else(expired)?;
    let mut registry = p.recovery.lock().unwrap();
    registry.0.retain(|_, h| h.until > time);
    ensure!(
        registry.0.len() < crate::connections::MAX_CONNECTIONS && !registry.0.contains_key(seat),
        expired()
    );
    let until = time + model::RECOVERY_SECONDS;
    let lease = p.controller.park(a, until)?;
    registry.0.insert(
        seat.clone(),
        Hold {
            connection_id: identity.connection_id.clone(),
            original: launch,
            launch_id: identity.launch_id.clone(),
            player: identity.player_id.clone(),
            instance: identity.instance_id.clone(),
            group: identity.group_id.clone(),
            room: room.id.clone(),
            label: room.label.clone(),
            lease,
            until,
            confirmed: false,
            claim: None,
            pending: None,
        },
    );
    Ok(())
}

// An old sender loses access when the seat expires, is released or changes hands.
pub(super) fn holds_connection(p: &Platform, seat: &str, id: &str) -> bool {
    p.recovery
        .lock()
        .unwrap()
        .0
        .get(seat)
        .is_some_and(|hold| hold.connection_id == id && hold.until > now())
}

pub(super) fn expire(p: &Platform) -> Result<()> {
    if !p.recovery.lock().unwrap().0.is_empty() {
        sweep(p, None)?;
    }
    Ok(())
}

// A generation is pending until upgrade commits, fails, or its short proof expires.
fn sweep(p: &Platform, scope: Option<(&Scope, &BTreeMap<String, u64>)>) -> Result<()> {
    let time = now();
    let data = p.db.read()?;
    let state = p.controller.snapshot();
    let attempts = p.connections.lock().unwrap();
    let mut registry = p.recovery.lock().unwrap();
    registry.0.retain(|seat, h| {
        let app = h.original.runtime_id();
        let Some(i) = state
            .games
            .get(app)
            .filter(|i| i.phase == Phase::Ready && i.attempt == h.instance)
        else {
            return false;
        };
        if !i
            .leases
            .get(&h.lease)
            .is_some_and(|l| l.session == ":held" && l.expires > time)
        {
            return false;
        }
        if h.pending.as_ref().is_some_and(|id| {
            attempts
                .0
                .get(id)
                .is_none_or(|a| a.state.terminal() || a.identity.exp <= time)
        }) {
            h.pending = None;
        }
        if let Some((s, seats)) = scope
            && s.runtime_id() == app
            && s.instance_id == h.instance
        {
            match seats.get(seat) {
                Some(0) => h.confirmed = false,
                Some(deadline) => {
                    if *deadline < h.until {
                        if let Err(e) = p.controller.shorten_hold(app, &h.lease, *deadline) {
                            tracing::warn!(%e,"could not shorten recovery deadline");
                            h.until = 0;
                        } else {
                            h.until = *deadline;
                        }
                    }
                    h.confirmed = true;
                }
                None => h.until = 0,
            }
        }
        if !h.matches(&data, &h.original, time) {
            if let Err(e) = p.controller.take_parked(app, &h.lease, None) {
                tracing::warn!(%e,"could not release recovery reservation");
            }
            return false;
        }
        true
    });
    Ok(())
}
pub(super) fn reconcile(
    p: &Platform,
    scope: &Scope,
    seats: &BTreeMap<String, u64>,
) -> Result<Vec<String>> {
    sweep(p, Some((scope, seats)))?;
    // A snapshot can race the gateway observing the loss. Only abandon a
    // server-side hold once neither side of an active handoff can still own it.
    let attempts = p.connections.lock().unwrap();
    let registry = p.recovery.lock().unwrap();
    Ok(seats
        .iter()
        .filter(|(seat, until)| {
            **until > 0
                && !registry.0.contains_key(*seat)
                && !attempts.0.values().any(|a| {
                    a.identity.instance_id == scope.instance_id
                        && a.identity.seat_id.as_ref() == Some(*seat)
                        && !a.state.terminal()
                })
        })
        .map(|(id, _)| id.clone())
        .collect())
}
pub(super) fn list(p: &Platform, id: &str, l: &Launch) -> Result<Value> {
    sweep(p, None)?;
    let data = p.db.read()?;
    let now = now();
    let mut registry = p.recovery.lock().unwrap();
    let mut result = Vec::new();
    for h in registry
        .0
        .values_mut()
        .filter(|h| h.confirmed && h.pending.is_none() && h.matches(&data, l, now))
    {
        let claim = Claim {
            launch: id.into(),
            value: secret(),
            until: h.until.min(now + 30),
        };
        result.push(json!({"session_id":h.room,"label":h.label,"until":h.until,"claim":claim.value,"claim_expires":claim.until}));
        h.claim = Some(claim);
    }
    Ok(json!(result))
}

pub(super) fn claim(
    p: &Platform,
    id: &str,
    l: &Launch,
    attempt: &str,
    value: &str,
) -> Result<(String, String, String, u64)> {
    sweep(p, None)?;
    let data = p.db.read()?;
    let time = now();
    let mut registry = p.recovery.lock().unwrap();
    let (seat, h) = registry
        .0
        .iter_mut()
        .find(|(_, h)| {
            h.confirmed
                && h.pending.is_none()
                && h.matches(&data, l, time)
                && h.claim
                    .as_ref()
                    .is_some_and(|c| c.value == value && c.launch == id && c.until > time)
        })
        .ok_or_else(expired)?;
    h.pending = Some(attempt.into());
    h.claim = None;
    Ok((
        seat.clone(),
        h.room.clone(),
        h.lease.clone(),
        h.until.min(time + 20),
    ))
}

fn pending<'a>(r: &'a Registry, a: &Attempt) -> Result<&'a Hold> {
    let i = &a.identity;
    r.0.get(i.seat_id.as_ref().ok_or_else(expired)?)
        .filter(|h| {
            h.pending.as_ref() == Some(&i.connection_id)
                && h.lease == a.lease_id
                && h.instance == i.instance_id
                && h.until > now()
                && i.exp > now()
        })
        .ok_or_else(expired)
}

pub(super) fn validate(p: &Platform, a: &Attempt, l: &Launch) -> Result<()> {
    let data = p.db.read()?;
    let reg = p.recovery.lock().unwrap();
    ensure!(pending(&reg, a)?.matches(&data, l, now()), expired());
    Ok(())
}

pub(super) fn attach(p: &Platform, a: &Attempt) -> Result<()> {
    let i = &a.identity;
    if i.seat_id.is_none() || i.request.action != model::Action::Resume {
        return Ok(());
    }
    let mut reg = p.recovery.lock().unwrap();
    let h = pending(&reg, a)?;
    let state = p.controller.snapshot();
    let lease = state
        .games
        .get(i.runtime_id())
        .and_then(|s| s.leases.get(&a.lease_id))
        .ok_or_else(expired)?;
    // Both stores are protected by publishing. On write failure the parked
    // lease remains bounded and no new server can be started by this path.
    p.db.edit(|d| {
        let launch = d.launches.get(&i.launch_id).ok_or_else(expired)?;
        d.authorize_launch(&i.launch_id, launch, now())?;
        ensure!(h.matches(d, launch, now()), expired());
        let l = d.launches.get_mut(&i.launch_id).unwrap();
        l.lease_id = Some(a.lease_id.clone());
        l.lease_token = Some(lease.token.clone());
        Ok(())
    })?;
    p.controller
        .take_parked(i.runtime_id(), &a.lease_id, Some(&i.launch_id))?;
    reg.0.remove(i.seat_id.as_ref().unwrap());
    Ok(())
}

pub(super) fn release(p: &Platform, id: &str, key: Option<&str>) -> Result<()> {
    expire(p)?;
    let mut registry = p.recovery.lock().unwrap();
    let mut failed = None;
    registry.0.retain(|_, h| {
        if h.launch_id != id || key.is_some() && h.original.lease_id.as_deref() != key {
            return true;
        }
        if let Err(e) = p
            .controller
            .take_parked(h.original.runtime_id(), &h.lease, None)
        {
            failed = Some(e);
            return true;
        }
        false
    });
    failed.map_or(Ok(()), Err)
}
