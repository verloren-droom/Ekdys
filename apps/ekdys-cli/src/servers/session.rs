//! No account cache: borrow the selected configuration for one original command.
use super::*;
use ekdys_peer::{
    Control as Network,
    account::{
        DeviceSelection,
        password::{self, Credential, LoginName, UserSelection},
        session::{self, AccountSession},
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
pub struct DeviceLogin<'a> {
    pub package: &'a Package,
    pub instance: &'a str,
    pub selection: &'a DeviceSelection,
    pub chain: &'a [u8],
    pub key: Zeroizing<Vec<u8>>,
}
impl Registry {
    pub fn login<T>(
        &self,
        login: DeviceLogin<'_>,
        control: &Control<'_>,
        sign: impl FnOnce(&[u8]) -> Result<[u8; 64], &'static str>,
        operation: impl FnOnce(
            &mut AccountSession<'_, '_, '_>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
        finished: impl FnOnce(T, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        login.selection.validate()?;
        self.account_connection(
            AccountConnection {
                route: AccountRoute::Plugin {
                    package: login.package,
                    instance: login.instance,
                },
                chain: login.chain,
                key: login.key,
                scope: session::SCOPE,
            },
            control,
            |conversation, current| {
                session::login(conversation, login.selection, sign, |session| {
                    operation(session, current)
                })
            },
            finished,
        )
    }
}

pub struct PasswordLogin<'a> {
    pub package: &'a Package,
    pub instance: &'a str,
    pub selection: &'a ekdys_peer::account::password::UserSelection,
    pub chain: &'a [u8],
    pub key: Zeroizing<Vec<u8>>,
    pub password: Zeroizing<String>,
}
pub struct HostPasswordLogin<'a> {
    pub selection: &'a ekdys_peer::account::password::UserSelection,
    pub chain: &'a [u8],
    pub key: Zeroizing<Vec<u8>>,
    pub password: Zeroizing<String>,
    pub target: Option<PluginAccountTarget<'a>>,
}
pub struct PluginAccountTarget<'a> {
    pub package: &'a Package,
    pub connection_sha256: &'a str,
}
impl Registry {
    /// Compare full trusted transport identities before sharing the login
    /// connection. An explicit local or other server route cannot use this link.
    pub fn shares_account_connection(
        &self,
        package: &Package,
        override_package: Option<&Package>,
        control: &Control<'_>,
    ) -> Result<bool, &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        let id = &package.manifest().id;
        if !package.manifest().has_server_connection() {
            return Ok(false);
        }
        let destination = match active.selected(package, id, control) {
            Ok(destination) => destination,
            Err(
                "server_binding_local"
                | "server_binding_package_changed"
                | "server_default_missing",
            ) => return Ok(false),
            Err(error) => return Err(error),
        };
        let login = match override_package {
            Some(owner) if owner.sha256() != package.sha256() => return Ok(false),
            Some(package) => active.selected(package, &package.manifest().id, control)?,
            None => active.configuration.default_server()?,
        };
        Ok(login.connection_reference() == destination.connection_reference())
    }

    pub fn login_password<T>(
        &self,
        login: HostPasswordLogin<'_>,
        control: &Control<'_>,
        operation: impl FnOnce(
            &mut AccountSession<'_, '_, '_>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
        finished: impl FnOnce(T, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::password;
        login.selection.to_bytes()?;
        self.account_connection(
            AccountConnection {
                route: match login.target {
                    Some(target) if control.live.is_some() => AccountRoute::Override(target),
                    Some(_) => return Err("server_binding_invalid"),
                    None => AccountRoute::Default,
                },
                chain: login.chain,
                key: login.key,
                scope: if control.live.is_some() {
                    ekdys_peer::account::live::SCOPE
                } else {
                    password::SCOPE
                },
            },
            control,
            |conversation, current| {
                password::login(conversation, login.selection, login.password, |session| {
                    operation(session, current)
                })
            },
            finished,
        )
    }
}

// Shared selected configuration and transport lifetime, without shared login state.
enum AccountRoute<'a> {
    Default,
    Override(PluginAccountTarget<'a>),
    Plugin {
        package: &'a Package,
        instance: &'a str,
    },
}
struct AccountConnection<'a> {
    route: AccountRoute<'a>,
    chain: &'a [u8],
    key: Zeroizing<Vec<u8>>,
    scope: &'static str,
}
impl Registry {
    pub fn preview_plugin_media(
        &self,
        login: PasswordLogin<'_>,
        request: &ekdys_peer::account::media::PluginRequest,
        control: &Control<'_>,
        finished: impl FnOnce(
            Result<ekdys_peer::account::media::Output, ekdys_peer::account::media::Failure>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::media;
        login.selection.to_bytes()?;
        self.account_connection(
            AccountConnection {
                route: AccountRoute::Plugin {
                    package: login.package,
                    instance: login.instance,
                },
                chain: login.chain,
                key: login.key,
                scope: media::PLUGIN_SCOPE,
            },
            control,
            |conversation, _| {
                media::preview_plugin(conversation, login.selection, login.password, request)
            },
            finished,
        )
    }

    pub fn preview_media(
        &self,
        login: PasswordLogin<'_>,
        request: &ekdys_peer::account::media::Request,
        control: &Control<'_>,
        finished: impl FnOnce(
            Result<ekdys_peer::account::media::Output, ekdys_peer::account::media::Failure>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::media;
        login.selection.to_bytes()?;
        self.account_connection(
            AccountConnection {
                route: AccountRoute::Plugin {
                    package: login.package,
                    instance: login.instance,
                },
                chain: login.chain,
                key: login.key,
                scope: media::SCOPE,
            },
            control,
            |conversation, _| {
                media::preview(conversation, login.selection, login.password, request)
            },
            finished,
        )
    }

    pub fn rotate_password(
        &self,
        login: PasswordLogin<'_>,
        control: &Control<'_>,
        confirm: impl FnOnce(&ekdys_peer::account::Candidate) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            ekdys_peer::account::rotation::Receipt,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::rotation;
        login.selection.to_bytes()?;
        let confirmation = rotation::Confirmation::default();
        confirmation.result(self.account_connection(
            AccountConnection {
                route: AccountRoute::Plugin {
                    package: login.package,
                    instance: login.instance,
                },
                chain: login.chain,
                key: login.key,
                scope: rotation::SCOPE,
            },
            control,
            |conversation, _| {
                rotation::rotate(
                    conversation,
                    login.selection,
                    login.password,
                    confirm,
                    &confirmation,
                )
            },
            finished,
        ))
    }

    pub fn manage_devices(
        &self,
        login: PasswordLogin<'_>,
        request: ekdys_peer::account::devices::Request,
        control: &Control<'_>,
        sign: impl FnOnce(&[u8]) -> Result<[u8; 64], &'static str>,
        confirm: impl FnOnce(&ekdys_peer::account::devices::Candidate) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            ekdys_peer::account::devices::Candidate,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::devices;
        login.selection.to_bytes()?;
        request.bytes()?;
        let confirmation = devices::Confirmation::default();
        confirmation.result(self.account_connection(
            AccountConnection {
                route: AccountRoute::Plugin {
                    package: login.package,
                    instance: login.instance,
                },
                chain: login.chain,
                key: login.key,
                scope: devices::SCOPE,
            },
            control,
            |conversation, _| {
                devices::manage(
                    conversation,
                    devices::Change {
                        selected: login.selection,
                        password: login.password,
                        request,
                    },
                    sign,
                    confirm,
                    &confirmation,
                )
            },
            finished,
        ))
    }

    fn account_connection<T>(
        &self,
        login: AccountConnection<'_>,
        control: &Control<'_>,
        operation: impl FnOnce(
            &mut ekdys_peer::Conversation<'_, '_>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
        finished: impl FnOnce(T, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        let use_password_only = login.chain.is_empty()
            && login.key.is_empty()
            && matches!(&login.route, AccountRoute::Default)
            && matches!(
                login.scope,
                ekdys_peer::account::password::SCOPE | ekdys_peer::account::live::SCOPE
            );
        let server = match login.route {
            AccountRoute::Default => {
                active.current(control)?;
                active.configuration.default_server()?
            }
            AccountRoute::Plugin { package, instance } => {
                active.selected(package, instance, control)?
            }
            AccountRoute::Override(target) => {
                let manifest = target.package.manifest();
                if !manifest.has_server_connection()
                    || !active.configuration.bindings.iter().any(|binding| {
                        binding.instance == manifest.id
                            && matches!(binding.route, Destination::Server(_))
                    })
                {
                    return Err("server_override_required");
                }
                let server = active.selected(target.package, &manifest.id, control)?;
                if server.connection_reference()["connectionSha256"] != target.connection_sha256 {
                    return Err("server_origin_mismatch");
                }
                server
            }
        };
        if control.live.is_some() {
            // The immutable session retains its selection and checks it before
            // traffic. Release the writer lease so another explicit endpoint
            // can be selected or edited without waiting for logout.
            active.target.release()?;
        }
        let current = || active.current(control);
        let network = match control.live {
            Some(lifetime) => Network::for_live(lifetime, control.cancelled),
            None => {
                Network::new(Instant::now(), control.cancelled).with_deadline(control.deadline())
            }
        }
        .with_traffic(control.traffic);
        if let Some(traffic) = control.traffic {
            traffic.restart();
        }
        let result = network.with_release(&current, |guarded| {
            if use_password_only {
                let (client, address, name) = server.password_client(control.live.is_some())?;
                client.converse(address, name, guarded, |conversation| {
                    operation(conversation, &current)
                })
            } else {
                let (pairing, address, name) =
                    server.account_pairing(login.chain, login.key, login.scope)?;
                pairing.converse(address, name, guarded, |conversation| {
                    operation(conversation, &current)
                })
            }
        })?;
        current()?;
        let delivered = finished(result, &current);
        let final_check = current();
        delivered.and(final_check)
    }
}
