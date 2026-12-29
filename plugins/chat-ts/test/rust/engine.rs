use crate::engine::{Engine, Evaluation};
use crate::test_support::engine;
use ekdys_package::Package;
use std::{sync::Arc, time::Duration};

pub(crate) fn chat_engine(users: [&str; 2]) -> Engine {
    chat_engine_with_lifetime(users, Duration::from_secs(60))
}

pub(crate) fn chat_engine_with_lifetime(users: [&str; 2], lifetime: Duration) -> Engine {
    use ekdys_core::Capability;
    use ekdys_executor::WorkerCommand;
    use std::path::Path;

    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bundle = project.join("../../plugins/chat-ts/dist/server");
    let package = Package::read(&bundle).unwrap();
    let worker = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("ekdys-worker");
    let evaluation: Arc<Evaluation> = Arc::new(move |source, input, cancel, report| {
        ekdys_executor::execute(
            WorkerCommand::new(&worker),
            source,
            input,
            Duration::from_secs(1),
            cancel,
            report,
        )
        .inspect_err(|error| eprintln!("chat test worker: {error:?}, {report:?}"))
        .map_err(Into::into)
    });
    let subjects = users.map(|user| crate::subjects::account_subject(user).unwrap());
    let mut engine = engine(package, None, lifetime, evaluation, subjects).unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        engine.approve_application(capability).unwrap();
    }
    engine
}
