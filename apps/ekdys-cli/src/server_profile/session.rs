//! Scoped account login to a trusted public deployment.

use super::{Control, ServerProfile, parse_hex};
use ekdys_peer::{
    Control as Network,
    account::{
        password::{self, Credential, LoginName, UserSelection},
        session::AccountSession,
    },
};

impl ServerProfile {
    pub fn login_public_account<T>(
        &self,
        name: &LoginName<'_>,
        credential: Credential,
        control: &Control<'_>,
        operation: impl FnOnce(
            &mut AccountSession<'_, '_, '_>,
            &UserSelection,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
        finished: impl FnOnce(T, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let (authority, deployment) = self.password_selection()?.ok_or("server_profile_invalid")?;
        let selection = name.selection();
        if self.administrator_profile()
            || parse_hex::<32>(authority) != Some(selection.instance)
            || parse_hex::<32>(deployment) != Some(selection.deployment)
        {
            return Err("server_profile_invalid");
        }
        let lifetime = control.live.ok_or("server_request_invalid")?;
        let (client, address, name_on_certificate) = self.password_client(true)?;
        let current = || control.check();
        let network = Network::for_live(lifetime, control.cancelled).with_traffic(control.traffic);
        if let Some(traffic) = control.traffic {
            traffic.restart();
        }
        let result = network.with_release(&current, |guarded| {
            client.converse(
                address,
                name_on_certificate,
                guarded,
                |conversation| match name {
                    LoginName::Subject(selected) => {
                        password::login_public(conversation, selected, credential, |session| {
                            operation(session, selected, &current)
                        })
                    }
                    LoginName::Mailbox(login) => {
                        login.login(conversation, credential, |session, selected| {
                            operation(session, selected, &current)
                        })
                    }
                },
            )
        })?;
        current()?;
        finished(result, &current)?;
        current()
    }
}
