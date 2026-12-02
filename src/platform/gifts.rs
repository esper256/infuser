//! A gift offers one published game to every other group.
//! Each group accepts or dismisses on its own. Pending means that group has no
//! decision row, so a group created after the gift still sees it as pending.
//! An active visit for the same game wins over an accepted gift.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub struct Gift {
    pub app: String,
    /// Operator profile key. Display paths never return this.
    pub by: String,
    pub created: u64,
    #[serde(default)]
    pub withdrawn: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Accepted { at: u64, by: String },
    Dismissed,
}

/// One JSON document, same shape as the visits table: the gift catalog plus
/// each group's decision. Withdrawal keeps the row so older decisions and
/// deployment saves stay associated with the gift.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Records {
    pub gifts: BTreeMap<String, Gift>,
    pub state: BTreeMap<String, BTreeMap<String, Choice>>,
}

#[derive(Clone, Copy)]
pub enum Entitlement<'a> {
    Visit { id: &'a str },
    Gift { id: &'a str },
}

pub struct Incoming<'a> {
    pub id: &'a str,
    pub gift: &'a Gift,
    pub choice: Option<&'a Choice>,
}

impl Data {
    /// Visit first, then an accepted gift. The source group is entitled by
    /// ownership and gets `None`. An unlisted or withdrawn gift does not entitle.
    pub fn deployment_entitled<'a>(
        &'a self,
        group: &str,
        app: &str,
        time: u64,
    ) -> Option<Entitlement<'a>> {
        if self.groups.app(app) == group {
            return None;
        }
        if let Some((id, visit)) = self.active_visit(group, time)
            && visit.games.contains(app)
            && self.apps.contains_key(app)
        {
            return Some(Entitlement::Visit { id });
        }
        let (id, gift) = self.accepted_gift(group, app)?;
        self.apps
            .get(app)
            .is_some_and(|game| game.listed && !gift.withdrawn)
            .then_some(Entitlement::Gift { id })
    }

    /// One pass over apps and groups. Callers reuse this instead of scanning again.
    pub fn entitled_deployments(&self, time: u64) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for app in self.apps.keys() {
            for group in self.groups.names.keys() {
                if self.deployment_entitled(group, app, time).is_some() {
                    pairs.push((app.clone(), group.clone()));
                }
            }
        }
        pairs
    }

    pub fn accepted_gift<'a>(&'a self, group: &str, app: &str) -> Option<(&'a str, &'a Gift)> {
        self.gifts.gifts.iter().find_map(|(id, gift)| {
            (gift.app == app
                && !gift.withdrawn
                && self.groups.app(&gift.app) != group
                && matches!(
                    self.gifts
                        .state
                        .get(id)
                        .and_then(|groups| groups.get(group)),
                    Some(Choice::Accepted { .. })
                ))
            .then_some((id.as_str(), gift))
        })
    }

    /// Listed gifts whose source group is not `group`. Missing state is pending.
    pub fn incoming_gifts<'a>(&'a self, group: &str) -> Vec<Incoming<'a>> {
        let mut rows: Vec<_> = self
            .gifts
            .gifts
            .iter()
            .filter(|(_, gift)| {
                !gift.withdrawn
                    && self.groups.app(&gift.app) != group
                    && self.apps.get(&gift.app).is_some_and(|game| game.listed)
            })
            .map(|(id, gift)| Incoming {
                id,
                gift,
                choice: self
                    .gifts
                    .state
                    .get(id)
                    .and_then(|groups| groups.get(group)),
            })
            .collect();
        rows.sort_by_key(|row| (row.gift.created, row.id));
        rows
    }

    pub fn forget_gifts(&mut self, app: &str) {
        let ids: Vec<_> = self
            .gifts
            .gifts
            .iter()
            .filter(|(_, gift)| gift.app == app)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.gifts.gifts.remove(&id);
            self.gifts.state.remove(&id);
        }
    }
}
