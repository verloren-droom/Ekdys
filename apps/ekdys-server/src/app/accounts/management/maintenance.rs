//! One confirmed, one-shot maintenance operation owned by the active deployment supervisor.
use super::*;
use ekdys_peer::account::{
    announcement::{Change, Trigger},
    management::{Maintenance, MaintenanceAction},
};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

pub(super) struct Pending {
    id: String,
    action: MaintenanceAction,
    notice: Change,
    generation: u64,
    plan: [u8; 32],
    recipients: Vec<String>,
    due: u64,
    confirmed: usize,
    next: Instant,
}
fn now_ms() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "announcement_clock")?
        .as_millis()
        .try_into()
        .map_err(|_| "announcement_clock")
}
fn rejected(code: &str) -> Value {
    json!({"state":"rejected","code":code})
}
impl Supervisor {
    pub(super) fn invalidate_maintenance(&mut self) {
        if let Some(job) = self.pending.take() {
            self.last_maintenance = Some(json!({"id":job.id,"state":"changed"}));
        }
    }

    pub(super) fn maintenance_wakeup(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.next)
    }
    pub(super) fn protects_rule(&self, id: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| p.id == id)
    }
    fn maintenance_plan_hash(&self) -> Result<[u8; 32], &'static str> {
        Ok(ekdys_peer::account::management::plan_hash(
            &serde_json::to_vec(&self.plan).map_err(|_| "management_plan_invalid")?,
        ))
    }
    fn eligible(&self, action: &MaintenanceAction) -> bool {
        match action {
            MaintenanceAction::Restart | MaintenanceAction::Stop => self.process.is_some(),
            MaintenanceAction::Start => self.process.is_none() && self.plan.serve.is_some(),
            MaintenanceAction::PublishPackages(hash) => {
                self.plan
                    .publication
                    .as_ref()
                    .is_some_and(|p| p.is_packages())
                    && self.plan.publication_hash().ok().flatten() == Some(*hash)
            }
        }
    }
    fn maintenance_list(&self) -> Value {
        let plan = self.pending.as_ref().map(|p| {
            json!({"id":p.id,"action":p.action,"notice":p.notice,"generation":p.generation,
            "due":p.due,"confirmed":p.confirmed,"recipients":p.recipients.len()})
        });
        json!({"state":"listed","plan":plan,"last":self.last_maintenance})
    }
    pub(super) fn maintenance(
        &mut self,
        command: Maintenance,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let Some(announcements) = self.announcements.as_ref() else {
            return Ok(rejected("announcement_unavailable"));
        };
        match command {
            Maintenance::List => Ok(self.maintenance_list()),
            Maintenance::Cancel { id } => {
                if !self.protects_rule(&id) {
                    return Ok(rejected("maintenance_changed"));
                }
                let receipt = announcements.change(Change::Remove { id: id.clone() }, check)?;
                if receipt["state"] != "removed" {
                    return Ok(receipt);
                }
                self.pending = None;
                self.last_maintenance = Some(json!({"id":id,"state":"cancelled"}));
                Ok(self.maintenance_list())
            }
            Maintenance::Save {
                previous,
                generation,
                action,
                notice,
            } => {
                if previous.as_deref() != self.pending.as_ref().map(|p| p.id.as_str())
                    || generation != self.generation
                    || !self.eligible(&action)
                {
                    return Ok(rejected("maintenance_changed"));
                }
                let Change::Create {
                    recipients,
                    at,
                    trigger: Trigger::Immediate | Trigger::Scheduled,
                    ..
                } = &notice
                else {
                    return Ok(rejected("maintenance_invalid"));
                };
                let now = now_ms()?;
                let due = at.unwrap_or(now);
                let delay = Duration::from_millis(due.saturating_sub(now));
                if delay >= self.expires.saturating_duration_since(Instant::now()) {
                    return Ok(rejected("maintenance_lifetime"));
                }
                let Some(directory) = self.directory() else {
                    return Ok(rejected("announcement_recipient_unavailable"));
                };
                let available = directory.enabled_recipients(check)?;
                let audience = recipients.clone().unwrap_or_else(|| available.clone());
                if audience.is_empty() || !audience.iter().all(|id| available.contains(id)) {
                    return Ok(rejected("announcement_recipient_unavailable"));
                }
                let plan = self.maintenance_plan_hash()?;
                let receipt = announcements.change_selected(
                    notice.clone(),
                    previous.as_deref(),
                    Some(&audience),
                    check,
                )?;
                if receipt["state"] != "created" {
                    return Ok(receipt);
                }
                let id = receipt["id"]
                    .as_str()
                    .ok_or("account_management_unknown")?
                    .to_owned();
                self.pending = Some(Pending {
                    id,
                    action,
                    notice,
                    generation,
                    plan,
                    recipients: audience,
                    due,
                    confirmed: 0,
                    next: Instant::now() + delay,
                });
                Ok(self.maintenance_list())
            }
        }
    }
    pub(super) fn tick(
        &mut self,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self
            .maintenance_wakeup()
            .is_none_or(|wake| Instant::now() < wake)
        {
            return Ok(());
        }
        let mut job = self.pending.take().expect("due maintenance");
        let id = job.id.clone();
        let result = (|| {
            check()?;
            if job.generation != self.generation
                || job.plan != self.maintenance_plan_hash()?
                || !self.eligible(&job.action)
            {
                return Ok("changed");
            }
            let now = now_ms()?;
            if now < job.due {
                job.next = Instant::now()
                    + Duration::from_millis(job.due - now)
                        .min(self.expires.saturating_duration_since(Instant::now()));
                self.pending = Some(job);
                return Ok("waiting");
            }
            job.confirmed = match self
                .announcements
                .as_ref()
                .ok_or("announcement_unavailable")?
                .confirmed_count(&job.id, &job.recipients)
            {
                Ok(count) => count,
                Err("announcement_missing") => return Ok("changed"),
                Err(code) => return Err(code),
            };
            if job.confirmed < job.recipients.len() {
                job.next = Instant::now() + Duration::from_secs(2);
                self.pending = Some(job);
                return Ok("waiting");
            }
            check()?;
            let receipt = self.execute_logged(job.action.into(), channel, reading, check)?;
            Ok(
                if matches!(
                    receipt["state"].as_str(),
                    Some("ready" | "stopped" | "published")
                ) {
                    "completed"
                } else {
                    "rejected"
                },
            )
        })();
        match result {
            Ok("waiting") => {}
            Ok(state) => self.last_maintenance = Some(json!({"id":id,"state":state})),
            Err(code) => {
                self.last_maintenance = Some(json!({"id":id,"state":"unknown","code":code}));
                // A deployment channel failure requires the same fail-closed cleanup as direct management.
                return Err(code);
            }
        }
        Ok(())
    }
}
