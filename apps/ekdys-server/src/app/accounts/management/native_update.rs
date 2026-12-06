use ekdys_core::encoding::parse_hex;
use ekdys_peer::account::management::NativeUpdateSelection;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) struct NativeUpdate {
    pub prefix: PathBuf,
    pub key: String,
    roots: PathBuf,
    crls: PathBuf,
}

impl NativeUpdate {
    pub fn parse(
        prefix: &OsString,
        key: &OsString,
        roots: &OsString,
        crls: &OsString,
    ) -> Result<Self, &'static str> {
        let bad = "management_native_configuration_invalid";
        let public_path = |value: &OsString| {
            let path = Path::new(value);
            if !path.is_absolute() {
                return Err(bad);
            }
            path.canonicalize().map_err(|_| bad)
        };
        let prefix = public_path(prefix)?;
        let key = key
            .to_str()
            .filter(|key| parse_hex::<32>(key).is_some_and(|key| key != [0; 32]))
            .ok_or(bad)?;
        let supervisor = std::env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|_| bad)?;
        if supervisor.starts_with(&prefix) {
            return Err(bad);
        }
        Ok(Self {
            prefix,
            key: key.to_owned(),
            roots: public_path(roots)?,
            crls: public_path(crls)?,
        })
    }

    pub fn execute(
        &self,
        selection: Option<NativeUpdateSelection>,
        deadline: Instant,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let apply = selection.is_some();
        let mut arguments = vec![
            if apply {
                "apply-github"
            } else {
                "check-github"
            }
            .into(),
            self.prefix.as_os_str().to_owned(),
            self.key.clone().into(),
            self.roots.as_os_str().to_owned(),
            self.crls.as_os_str().to_owned(),
        ];
        if let Some(selection) = selection {
            arguments.extend([selection.current.into(), selection.candidate.into()]);
        }
        let mut output = Vec::new();
        match ekdys_update::run_controlled(&arguments, &mut output, deadline, current) {
            Ok(()) => {
                let mut receipt: Value = serde_json::from_slice(&output).map_err(|_| {
                    if apply {
                        "update_commit_unknown_delivery_failed"
                    } else {
                        "management_output_invalid"
                    }
                })?;
                receipt["state"] = if apply {
                    "native-update-applied"
                } else {
                    "native-update-checked"
                }
                .into();
                Ok(receipt)
            }
            Err(error) if error.starts_with("update_") && !error.contains("unknown") => {
                current()?;
                Ok(json!({"state":"rejected","code":error}))
            }
            Err(error) => Err(error),
        }
    }
}
