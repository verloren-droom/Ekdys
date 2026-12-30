//! Independently selected deployment paths, commands and publication candidates.
use super::super::super::{package_publication, startup};
use super::users::plugin_application;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_package::Package;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{ffi::OsString, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    #[serde(deserialize_with = "serve_selection")]
    pub(super) serve: Option<Vec<String>>,
    pub(super) publication: Option<Publication>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Publication {
    pub(super) arguments: Vec<String>,
    #[serde(deserialize_with = "serve_selection")]
    pub(super) serve: Option<Vec<String>>,
}

fn serve_selection<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Option::deserialize(deserializer)
}
impl Publication {
    pub(super) fn is_packages(&self) -> bool {
        self.arguments[5] == "--publish-packages"
    }
}
impl Plan {
    pub(super) fn logo(
        &self,
        target: &ekdys_peer::account::management::PluginTarget,
    ) -> Result<Value, &'static str> {
        use ekdys_peer::account::management::PluginRole;
        let mut rejection = "management_plugin_changed";
        for serve in [
            self.serve.as_deref(),
            self.publication
                .as_ref()
                .filter(|p| p.is_packages())
                .and_then(|p| p.serve.as_deref()),
        ]
        .into_iter()
        .flatten()
        {
            let mut raw = native(serve);
            let paths = start_packages(&mut raw)?;
            let selected = match target.role {
                PluginRole::Application => Some(paths.application),
                PluginRole::Extension => paths.extension,
            };
            let Some(path) = selected else { continue };
            match Package::read_logo(path, &target.sha256) {
                Ok(logo) => {
                    return Ok(json!({
                        "state":"plugin_logo", "sha256":target.sha256, "png":logo.as_deref().map(encode_hex)
                    }));
                }
                Err("package_reference_mismatch") => continue,
                Err(_) => rejection = "management_plugin_unavailable",
            }
        }
        Ok(json!({"state":"rejected", "code":rejection}))
    }

    pub(super) fn parse(raw: &[u8], deployment: &[u8; 32]) -> Result<Self, &'static str> {
        let ekdys_core::JsonObject(plan): ekdys_core::JsonObject<Self> =
            serde_json::from_slice(raw).map_err(|_| "management_plan_invalid")?;
        if let Some(serve) = &plan.serve {
            start_packages(&mut plan_arguments(serve, deployment)?)?;
        }
        if let Some(publication) = &plan.publication {
            let mut serve = publication
                .serve
                .as_deref()
                .map(|args| plan_arguments(args, deployment))
                .transpose()?;
            let next = serve.as_mut().map(start_packages).transpose()?;
            let raw = plan_arguments(&publication.arguments, deployment)?;
            let selected = ekdys_server::current::input::arguments(&raw)?
                .ok_or("management_current_files_required")?;
            match selected {
                [mode, ..] if mode == "--publish-packages" => {
                    if package_publication::selection(selected)?.1 != next {
                        return Err("management_package_selection_mismatch");
                    }
                }
                [mode, _config, _checkpoint, _root, _old_hash, _new_hash]
                    if next.is_some()
                        && (mode == "--publish-credentials"
                            || mode == "--publish-authorization") => {}
                _ => return Err("management_plan_invalid"),
            }
        }
        Ok(plan)
    }
    pub(super) fn follow_account_directory(&mut self, receipt: &serde_json::Value) {
        let Some(args) = self
            .serve
            .as_mut()
            .filter(|args| args.first().is_some_and(|arg| arg == "--plugin-account"))
        else {
            return;
        };
        if let Some(hash) = args.get_mut(3)
            && let Some(committed) = receipt["recordHash"].as_str()
        {
            *hash = committed.into();
        }
    }
    /// Carry forward only an authorization change confirmed by this very child.
    /// Other control files and explicitly selected publication plans need their own selection.
    pub(super) fn follow_authorization(&mut self, receipt: &serde_json::Value) {
        let Some(args) = self.serve.as_mut() else {
            return;
        };
        let raw = native(args);
        let Ok(selected) = plugin_application::split(&raw) else {
            return;
        };
        let prefix = selected.map_or(0, |(_, serve)| raw.len() - serve.len());
        let Some(flag) = args
            .iter()
            .enumerate()
            .skip(prefix + 6)
            .find_map(|(i, arg)| (arg == "--authorization-state").then_some(i))
        else {
            return;
        };
        let Some(revision) = receipt["revision"].as_u64() else {
            return;
        };
        if revision <= args[prefix + 2].parse().unwrap_or(u64::MAX) {
            return;
        }
        let Some(path) = args.get(flag + 1) else {
            return;
        };
        let Some(state) = args.get(flag + 2) else {
            return;
        };
        if let Some(next) = ekdys_server::current::files::confirmed_authorization_hash(
            receipt,
            &args[prefix + 3],
            std::path::Path::new(path),
            state,
        ) {
            args[flag + 2] = next;
            args[prefix + 2] = revision.to_string();
            args[prefix + 3] = receipt["hash"]
                .as_str()
                .expect("verified manifest digest")
                .into();
        }
    }
    pub(super) fn publication_hash(&self) -> Result<Option<[u8; 32]>, &'static str> {
        self.publication
            .as_ref()
            .map(|publication| {
                let bytes =
                    serde_json::to_vec(publication).map_err(|_| "management_plan_invalid")?;
                let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
                digest.update(b"Ekdys managed publication\0\x01");
                digest.update(&bytes);
                Ok(digest.finish().as_ref().try_into().expect("SHA256"))
            })
            .transpose()
    }
}

fn native(args: &[String]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[derive(Serialize)]
pub(super) struct PackageSelection {
    application: Option<PackageEntry>,
    extension: Option<PackageEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "accountPlugin")]
    account_plugin: Option<AccountPlugin>,
}

#[derive(Serialize)]
struct AccountPlugin {
    sha256: String,
    action: String,
}

#[derive(Serialize)]
struct PackageEntry {
    name: String,
    version: String,
    sha256: String,
    #[serde(rename = "packageBytes")]
    package_bytes: usize,
    #[serde(rename = "hasLogo", skip_serializing_if = "std::ops::Not::not")]
    has_logo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
}

impl PackageSelection {
    pub(super) fn read(serve: Option<&[String]>) -> Result<Self, &'static str> {
        let Some(serve) = serve else {
            return Ok(Self {
                application: None,
                extension: None,
                account_plugin: None,
            });
        };
        let mut raw = native(serve);
        let account_plugin = account_binding(&raw)?.map(|(sha256, action)| AccountPlugin {
            sha256: encode_hex(&sha256),
            action: action.into(),
        });
        let paths = start_packages(&mut raw)?;
        Ok(Self {
            application: Some(PackageEntry::read(paths.application)?),
            extension: paths.extension.map(PackageEntry::read).transpose()?,
            account_plugin,
        })
    }
}

impl PackageEntry {
    fn read(path: &Path) -> Result<Self, &'static str> {
        let (manifest, package_bytes, sha256) = Package::read_metadata(path)?;
        Ok(Self {
            has_logo: ekdys_package::declares_logo(&manifest),
            name: manifest.name,
            version: manifest.version,
            sha256: encode_hex(&sha256),
            package_bytes,
            author: manifest.author,
            description: manifest.description,
            repository: manifest.repository,
        })
    }
}

fn plan_arguments(args: &[String], deployment: &[u8; 32]) -> Result<Vec<OsString>, &'static str> {
    // The input frame bounds the plan. Each command parser checks its own
    // argument groups, so optional account and startup settings can compose.
    if args.is_empty()
        || args
            .iter()
            .any(|a| a.is_empty() || a.len() > 4096 || a.contains(['\n', '\r', '\0']))
    {
        return Err("management_plan_invalid");
    }
    let raw = native(args);
    let command = if let Some((account, serve)) = plugin_application::split(&raw)? {
        plugin_application::binding(account)?;
        serve
    } else {
        &raw
    };
    ekdys_server::current::input::arguments(command)?.ok_or("management_current_files_required")?;
    if command[1].to_str().and_then(parse_hex::<32>) != Some(*deployment) {
        return Err("management_deployment_mismatch");
    }
    Ok(raw)
}
fn account_binding(raw: &[OsString]) -> Result<Option<([u8; 32], &str)>, &'static str> {
    plugin_application::split(raw)?
        .map(|(account, _)| plugin_application::binding(account))
        .transpose()
}

fn start_packages(raw: &mut Vec<OsString>) -> Result<startup::PackagePaths<'_>, &'static str> {
    if let Some((_, serve)) = plugin_application::split(raw)? {
        let prefix = raw.len() - serve.len();
        raw.drain(..prefix);
    }
    let selected =
        ekdys_server::current::input::arguments(raw)?.ok_or("management_current_files_required")?;
    if selected.first().is_none_or(|arg| arg != "--serve") {
        return Err("management_plan_invalid");
    }
    drop(raw.drain(..5));
    let provider = super::super::super::startup_provider_argument(raw)?;
    let args = raw.as_slice();
    let arguments = startup::Arguments::parse(&args[0], &args[1..], provider)?;
    // A supervised restart must ask for fresh grants, including previously saved Allow.
    if !arguments.has_persistent_authorization() {
        return Err("management_persistent_authorization_required");
    }
    if let startup::Operation::Serve { packages, .. } = arguments.operation {
        return Ok(packages);
    }
    Err("management_plan_invalid")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &Value) -> Result<Plan, &'static str> {
        Plan::parse(&serde_json::to_vec(value).unwrap(), &[0xaa; 32])
    }

    #[test]
    fn logo_checks_only_the_requested_role_and_distinguishes_a_failed_read() {
        use ekdys_peer::account::management::{PluginRole, PluginTarget};
        let app =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/widget-js");
        let mut serve = vec![
            "--current-files".into(),
            "a".repeat(64),
            "1".into(),
            "b".repeat(64),
            "60".into(),
            "--serve".into(),
            "--authorization-state".into(),
            "state".into(),
            "c".repeat(64),
            "cert".into(),
            "key".into(),
            "config".into(),
            "checkpoint".into(),
            "root".into(),
            "hash".into(),
            "worker".into(),
            app.to_str().unwrap().into(),
        ];
        let selection = PackageSelection::read(Some(&serve)).unwrap();
        let mut target = PluginTarget {
            role: PluginRole::Application,
            sha256: selection.application.unwrap().sha256,
            generation: 1,
        };
        serve.push(app.join("missing").to_str().unwrap().into());
        let plan = Plan {
            serve: Some(serve),
            publication: None,
        };
        assert_eq!(
            plan.logo(&target).unwrap(),
            json!({
                "state": "plugin_logo", "sha256":target.sha256, "png":null
            })
        );
        target.sha256 = "0".repeat(64);
        assert_eq!(
            plan.logo(&target).unwrap()["code"],
            "management_plugin_changed"
        );
        target.role = PluginRole::Extension;
        assert_eq!(
            plan.logo(&target).unwrap(),
            json!({
                "state":"rejected", "code":"management_plugin_unavailable"
            })
        );
    }

    #[test]
    fn account_receipt_advances_only_the_running_selection() {
        let old = "b".repeat(64);
        let selected = "c".repeat(64);
        let mut plan = Plan {
            serve: Some(vec![
                "--plugin-account".into(),
                "/users".into(),
                "a".repeat(64),
                old.clone(),
            ]),
            publication: Some(Publication {
                arguments: Vec::new(),
                serve: None,
            }),
        };
        plan.follow_account_directory(&serde_json::json!({"recordHash":selected}));
        assert_eq!(plan.serve.as_ref().unwrap()[3], selected);
        assert!(plan.publication.as_ref().unwrap().serve.is_none());

        plan.serve.as_mut().unwrap()[0] = "--current-files".into();
        plan.serve.as_mut().unwrap()[3] = old.clone();
        plan.follow_account_directory(&serde_json::json!({"recordHash":selected}));
        assert_eq!(plan.serve.unwrap()[3], old);
    }

    #[test]
    fn complete_account_options_compose_with_protected_startup() {
        let mut plan = json!({"serve": [
            "--plugin-account", "/users", "a".repeat(64), "b".repeat(64),
            "c".repeat(64), "chat", "--connection-limits", "11", "23",
            "--announcements", "/notices", "--additional-source", "192.168.1.6",
            "--publish-services", "--registration", "/mail", "d".repeat(64),
            "/roots", "/approvals",
            "--current-files", "a".repeat(64), "1", "e".repeat(64), "60",
            "--serve", "--startup-provider", "1".repeat(64),
            "--startup-credentials", "/startup", "2".repeat(64), "3".repeat(32), "/state",
            "/cert", "/key", "/config", "/checkpoint", "/worker", "/app", "/extension"
        ]});
        parse(&plan).unwrap();
        #[cfg(feature = "sqlcipher")]
        {
            let args = plan["serve"].as_array_mut().unwrap();
            let storage = args
                .iter()
                .position(|a| a == "--startup-credentials")
                .unwrap();
            args.splice(
                storage..storage,
                ["--storage-credentials".into(), "/reference".into()],
            );
            parse(&plan).unwrap();
        }
        let args = plan["serve"].as_array_mut().unwrap();
        let prefix = args
            .iter()
            .position(|arg| arg == "--current-files")
            .unwrap();
        args.insert(prefix, "extra".into());
        assert_eq!(parse(&plan).err(), Some("account_input_invalid"));
        let args = plan["serve"].as_array_mut().unwrap();
        args.remove(prefix);
        args.push("extra".into());
        assert!(parse(&plan).is_err());
    }

    #[test]
    fn publication_accepts_only_complete_credential_commands() {
        for mode in ["--publish-credentials", "--publish-authorization"] {
            let mut plan = json!({"serve": null, "publication": {
                "arguments": [
                    "--current-files", "a".repeat(64), "1", "b".repeat(64), "60",
                    mode, "/config", "/checkpoint", "c".repeat(64), "d".repeat(64), "e".repeat(64)
                ],
                "serve": [
                    "--current-files", "a".repeat(64), "2", "f".repeat(64), "60",
                    "--serve", "--authorization-state", "/state", "1".repeat(64),
                    "/cert", "/key", "/config", "/checkpoint", "c".repeat(64), "e".repeat(64),
                    "/worker", "/app"
                ]
            }});
            parse(&plan).unwrap();
            plan["publication"]["arguments"]
                .as_array_mut()
                .unwrap()
                .push("extra".into());
            assert_eq!(parse(&plan).err(), Some("management_plan_invalid"));
            let args = plan["publication"]["arguments"].as_array_mut().unwrap();
            args.pop();
            args.pop();
            assert_eq!(parse(&plan).err(), Some("management_plan_invalid"));
        }
    }

    #[test]
    fn plans_cannot_switch_deployment_or_inject_unbounded_arguments() {
        let mut args = vec![
            "--current-files".into(),
            "a".repeat(64),
            "1".into(),
            "b".repeat(64),
            "60".into(),
            "--serve".into(),
        ];
        plan_arguments(&args, &[0xaa; 32]).unwrap();
        assert_eq!(
            plan_arguments(&args, &[0xcc; 32]),
            Err("management_deployment_mismatch")
        );
        for argument in [String::new(), "secret\ncommand".into(), "a".repeat(4097)] {
            args.push(argument);
            assert_eq!(
                plan_arguments(&args, &[0xaa; 32]),
                Err("management_plan_invalid")
            );
            args.pop();
        }
        args[0] = "--serve".into();
        assert_eq!(
            plan_arguments(&args, &[0xaa; 32]),
            Err("management_current_files_required")
        );
    }

    #[test]
    fn empty_selection_must_be_explicit_and_agree_with_the_publication() {
        assert!(parse(&json!({"publication":null})).is_err());

        let args = vec![
            "--current-files".to_owned(),
            "a".repeat(64),
            "1".into(),
            "b".repeat(64),
            "60".into(),
            "--publish-packages".into(),
            "credentials".into(),
            "checkpoint".into(),
            "c".repeat(64),
            "d".repeat(64),
            "e".repeat(64),
            "--authorization-state".into(),
            "state".into(),
            "f".repeat(64),
        ];
        let mut plan =
            serde_json::json!({"serve":null,"publication":{"arguments":args,"serve":null}});
        parse(&plan).unwrap();
        plan["publication"]["arguments"]
            .as_array_mut()
            .unwrap()
            .push("application".into());
        assert_eq!(
            parse(&plan).err(),
            Some("management_package_selection_mismatch")
        );
    }
}
