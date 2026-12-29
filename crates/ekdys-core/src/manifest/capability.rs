use serde::{Deserialize, Serialize, de};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Server,
    Account,
    OptionalClient,
    Clipboard,
    Device,
}

// Keep the protocol name and the declaration policy together. Both manifests
// and returned actions require a string, even for unit variants.
macro_rules! capabilities {
    ($($variant:ident => ($name:literal, $kind:ident),)+) => {
        #[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize)]
        pub enum Capability {
            $(#[serde(rename = $name)] $variant,)+
        }

        impl Capability {
            #[cfg(test)]
            pub(super) const ALL: &[Self] = &[$(Self::$variant,)+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }

            fn kind(self) -> Kind {
                match self { $(Self::$variant => Kind::$kind,)+ }
            }
        }

        impl<'de> Deserialize<'de> for Capability {
            fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                match String::deserialize(d)?.as_str() {
                    $($name => Ok(Self::$variant),)+
                    _ => Err(de::Error::custom("unsupported capability")),
                }
            }
        }
    };
}

capabilities! {
    Echo => ("host.echo", Server),
    MediaDecode => ("host.media.decode", Server),
    Status => ("host.status", Server),
    AppHandle => ("host.app.handle", Server),
    EventSubscribe => ("host.event.subscribe", Server),
    EventRead => ("host.event.read", Server),
    AppInvoke => ("host.app.invoke", Server),
    RecordRead => ("host.record.read", Server),
    RecordWrite => ("host.record.write", Server),
    StorageRead => ("host.storage.read", Server),
    StorageWrite => ("host.storage.write", Server),
    ClipboardRead => ("client.clipboard.read", Clipboard),
    ClipboardWrite => ("client.clipboard.write", Clipboard),
    FileRead => ("client.file.read", Device),
    PeerConnect => ("client.peer.connect", OptionalClient),
    PeerListen => ("client.peer.listen", OptionalClient),
    AccountInvoke => ("client.account.invoke", Account),
    BackgroundRun => ("client.background.run", OptionalClient),
    CameraCapture => ("client.camera.capture", Device),
    MicrophoneRecord => ("client.microphone.record", Device),
    BluetoothScan => ("client.bluetooth.scan", Device),
    NfcRead => ("client.nfc.read", Device),
    HapticsPulse => ("client.haptics.pulse", Device),
    LocationApproximate => ("client.location.approximate", Device),
    NotificationShow => ("client.notification.show", Device),
    HttpsRequest => ("client.https.request", Device),
}

impl Capability {
    pub fn device_operation(self) -> bool {
        matches!(self.kind(), Kind::Clipboard | Kind::Device)
    }

    pub fn client_only(self) -> bool {
        self.kind() != Kind::Server
    }

    pub(super) fn allows_declaration(self, target: &str, required: bool) -> bool {
        match self.kind() {
            Kind::Server => target == "server",
            Kind::Account | Kind::Clipboard => target == "client",
            Kind::OptionalClient | Kind::Device => target == "client" && !required,
        }
    }
}
