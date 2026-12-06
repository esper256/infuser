//! Visit grants authorize play; they never change permanent membership or ownership.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
pub struct Participant {
    pub after_message: u64,
    pub ended: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Visit {
    pub name: String,
    pub host: String,
    pub participants: BTreeMap<String, Participant>,
    pub games: BTreeSet<String>,
    pub expires: u64,
    pub ended: bool,
}
impl Visit {
    pub fn active(&self, time: u64) -> bool {
        !self.ended && self.expires > time
    }
    pub fn participant(&self, email: &str) -> bool {
        self.participants.get(email).is_some_and(|p| !p.ended)
    }
}
impl Data {
    pub fn visit_access(&self, id: &str, email: &str, time: u64) -> Option<&Visit> {
        self.visits.get(id).filter(|v| {
            v.active(time)
                && self.profile_enabled(email)
                && (self.groups.member(email) == v.host || v.participant(email))
        })
    }
    pub fn active_visit(&self, host: &str, time: u64) -> Option<(&String, &Visit)> {
        self.visits
            .iter()
            .find(|(_, v)| v.host == host && v.active(time))
    }
    pub fn launch_allowed(&self, launch: &Launch, time: u64) -> bool {
        self.launch_access(launch, time).is_ok()
    }
    pub(crate) fn launch_access(
        &self,
        launch: &Launch,
        time: u64,
    ) -> std::result::Result<(), LaunchEnd> {
        if !self.profile_enabled(&launch.email) {
            return Err(LaunchEnd::ProfileDisabled);
        }
        if self.source_app(launch.runtime_id()) != launch.app {
            return Err(LaunchEnd::AccessRevoked);
        }
        let allowed = match &launch.visit {
            Some(id) => {
                if let Some(visit) = self.visit_access(id, &launch.email, time) {
                    self.apps.get(&launch.app).is_some_and(|app| app.listed)
                        && self.deployment_group(launch.runtime_id()) == visit.host
                        && (self.groups.app(&launch.app) == visit.host
                            || visit.games.contains(&launch.app))
                } else if self.member_gift_launch(launch) {
                    // A host member whose visit ended keeps playing an accepted gift.
                    true
                } else {
                    return Err(LaunchEnd::VisitEnded);
                }
            }
            None => match launch.deployment.as_deref() {
                Some(runtime) => {
                    let group = self.deployment_group(runtime);
                    // Visit or gift: a new visit must not revoke a member's open gift session.
                    // An unlisted source ends it even while a visit still covers the game.
                    self.groups.member(&launch.email) == group
                        && self.apps.get(&launch.app).is_some_and(|app| app.listed)
                        && self.deployment_entitled(group, &launch.app, time).is_some()
                }
                None => self.groups.allows(&launch.email, &launch.app),
            },
        };
        allowed.then_some(()).ok_or(LaunchEnd::AccessRevoked)
    }
    fn member_gift_launch(&self, launch: &Launch) -> bool {
        let Some(runtime) = launch.deployment.as_deref() else {
            return false;
        };
        let group = self.deployment_group(runtime);
        self.groups.member(&launch.email) == group
            && self.accepted_gift(group, &launch.app).is_some()
            && self.apps.get(&launch.app).is_some_and(|app| app.listed)
    }
    pub fn group_participant(&self, email: &str, group: &str, time: u64) -> bool {
        self.profile_enabled(email)
            && (self.groups.member(email) == group
                || self
                    .active_visit(group, time)
                    .is_some_and(|(_, v)| v.participant(email)))
    }
}
