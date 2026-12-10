//! Built-in local event endpoint. No server dependency or administrator role.
use super::*;
use ekdys_app::{
    Policy,
    engine::{Engine, Evaluation, StartupAuthorization},
};
use ekdys_core::Capability;
use ekdys_package::Package;
use std::{sync::Arc, time::Duration};

const USAGE: &str = "p2p events APP_DIR EXT_DIR_OR_- IPV4:PORT PEER_CERT_SHA256 CRL_SHA256 COUNT";
struct Ceiling {
    app: [u8; 32],
    extension: Option<[u8; 32]>,
}
impl Policy for Ceiling {
    fn allowed_capabilities<'a>(
        &'a self,
        package: &Package,
    ) -> Result<&'a [Capability], &'static str> {
        if package.sha256() == &self.app {
            Ok(&[Capability::AppHandle])
        } else if self.extension.as_ref() == Some(package.sha256()) {
            Ok(&[
                Capability::EventSubscribe,
                Capability::EventRead,
                Capability::AppInvoke,
            ])
        } else {
            Err("authorization_package_mismatch")
        }
    }
}
pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    let [_, app, extension, address, pin, crl, count] = args else {
        return Err(USAGE);
    };
    fn text(value: &OsString) -> Result<&str, &'static str> {
        value.to_str().ok_or("peer_arguments_invalid")
    }
    let address: SocketAddrV4 = text(address)?.parse().map_err(|_| "peer_address_invalid")?;
    peers::validate_address(address, true)?;
    let reference = Reference::new(text(pin)?, peers::events::SCOPE)?;
    let crl = text(crl)?;
    if ekdys_core::encoding::parse_hex::<32>(crl).is_none() {
        return Err("peer_revocation_reference_invalid");
    }
    let count = text(count)?
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=64).contains(n))
        .ok_or("peer_arguments_invalid")?;
    let app = Package::read(Path::new(app))?;
    let extension = if extension == "-" {
        None
    } else {
        Some(Package::read(Path::new(extension))?)
    };
    let ceiling = Ceiling {
        app: *app.sha256(),
        extension: extension.as_ref().map(|p| *p.sha256()),
    };
    // Preflight creates no grant or worker. Exact purposes are displayed below.
    let prepared = ekdys_app::engine::PreparedPlugins::new(app, extension, ceiling)?;
    let input = io::stdin();
    let mut channel = LocalChannel::new(input.as_fd()).map_err(|_| "peer_channel_required")?;
    let mut lengths = [0; 16];
    channel.read_exact(&mut lengths).map_err(input_error)?;
    let mut fields = Vec::with_capacity(4);
    for (length, max) in lengths.as_chunks::<4>().0.iter().zip([
        MAX_ROOTS_BYTES,
        MAX_REVOCATION_BYTES,
        MAX_CHAIN_BYTES,
        MAX_KEY_BYTES,
    ]) {
        let length = u32::from_be_bytes(*length) as usize;
        if length == 0 || length > max {
            return Err("peer_material_invalid");
        }
        let mut bytes = Zeroizing::new(vec![0; length]);
        channel.read_exact(&mut bytes).map_err(input_error)?;
        fields.push(bytes);
    }
    let key = fields.pop().ok_or("peer_material_invalid")?;
    let pairing = Pairing::new(
        reference,
        &fields[0],
        &fields[2],
        key,
        Revocations::new(crl, &fields[1])?,
    )?;
    drop(fields);
    let package = |package: &Package| serde_json::json!({"id":package.manifest().id,"sha256":encode_hex(package.sha256()),"permissions":package.manifest().permissions});
    let description=serde_json::to_string(&serde_json::json!({
        "operation":"local.events.listen","address":address,"peerSha256":text(pin)?,"crlSha256":crl,
        "scope":peers::events::SCOPE,"count":count,"deadlineMs":15000,
        "admission":{"maxAccepted":peers::Service::MAX_ACCEPTED,"maxPending":peers::Service::MAX_PENDING,"connectionDeadlineMs":peers::Service::CONNECTION_TIMEOUT.as_millis()},
        "application":package(prepared.application().0),"extension":prepared.extension().map(|(p,_)|package(p)),
        "authority":"local","subject":"subject:peer",
    })).map_err(|_|"peer_request_invalid")?;
    approve(&mut channel, Some((4, &description)))?;
    let path = super::super::execution::worker_path()?;
    let evaluate: Arc<Evaluation> = Arc::new(move |source, input, cancelled, report| {
        ekdys_executor::execute(
            ekdys_executor::WorkerCommand::new(&path),
            source,
            input,
            Duration::from_secs(1),
            cancelled,
            report,
        )
        .map_err(Into::into)
    });
    let mut engine = Engine::from_prepared(
        prepared,
        Duration::from_secs(15),
        evaluate,
        ["subject:local".into(), "subject:peer".into()],
        StartupAuthorization::Approved,
    )
    .map_err(|e| e.code())?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let network = Control::new(channel.started, &cancelled);
    let mut service = None;
    let result = (|| {
        let listener = Listener::bind(address, &network)?;
        ready(&mut channel, listener.local_addr()?)?;
        let endpoint = service.insert(peers::Service::new(listener, pairing, &network));
        for _ in 0..count {
            peers::events::respond(
                endpoint,
                ekdys_core::events::Access::ServerAndPeer,
                &network,
                &|| network.check(),
                |raw, access, current| {
                    engine.peer_event_operation("subject:peer", raw, access, current)
                },
            )?;
            engine.settle_extensions(channel.deadline, &cancelled)?;
        }
        endpoint.close()?;
        let stats = endpoint.stats();
        let summary=serde_json::to_vec(&serde_json::json!({"revision":engine.revision(),"inputRevision":engine.input_revision(),"requestFloor":engine.request_floor("subject:peer")?,"extensionCommitted":engine.metrics().extension_committed,"view":engine.view()?,
            "admission":{"accepted":stats.accepted,"dispatched":stats.dispatched,"rejected":stats.rejected,"pending":stats.pending,"pendingPeak":stats.pending_peak}})).map_err(|_|"peer_exchange_unknown")?;
        deliver(&mut channel, 9, &summary)
    })();
    let network_closed = service.as_mut().map_or(Ok(()), peers::Service::close);
    let closed = engine.close();
    match (result, closed.and(network_closed)) {
        (_, Err(_)) if service.as_ref().is_some_and(|s| s.stats().dispatched != 0) => {
            Err("peer_exchange_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("peer_cleanup_failed"),
        (Err(error), _) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}
