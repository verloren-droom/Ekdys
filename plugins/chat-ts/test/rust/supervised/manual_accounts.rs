//! A bounded local acceptance fixture. Synthetic mail stays on the private socket.
use super::*;
use ekdys_peer::{
    PasswordServer,
    account::{live, services},
};
use ekdys_server::accounts::{
    mail::{
        MailControl, MailMessage, MailTransport, SubmissionError, VerificationMailer,
        configuration::MailLimits,
    },
    users::{UserDirectory, email_workflow_rejected, password_workflow_rejected},
    verification::EmailChallenges,
};
use nix::poll::{PollFd, PollFlags, poll};
use std::{os::fd::AsFd, sync::Mutex};

type Mailbox = Arc<Mutex<Option<Zeroizing<Vec<u8>>>>>;

pub(super) struct Accounts {
    pub(super) login: SocketAddrV4,
    pub(super) registration: SocketAddrV4,
    pub(super) instance: String,
    directory: Option<Arc<Mutex<UserDirectory>>>,
    expires: Instant,
    mail: Mailbox,
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl Accounts {
    pub(super) fn start(
        mut owner: UserDirectory,
        current: &Current,
        pki: &pki::Pki,
        deployment: &str,
        approvals: RegistrationApprovals,
        expires: Instant,
        (local, additional_source): (Ipv4Addr, Option<Ipv4Addr>),
    ) -> Self {
        let make_listener = || {
            Listener::bind(
                SocketAddrV4::new(local, 0),
                &Control::new(Instant::now(), &|| false),
            )
            .unwrap()
        };
        let login_listener = make_listener();
        let registration_listener = make_listener();
        let login = login_listener.local_addr().unwrap();
        let registration = registration_listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let control = MailControl::new(expires, &stop);
        owner
            .bind_current_authority(
                ekdys_peer::current::Client::read_local(&mut current.material.as_slice()).unwrap(),
                &control,
            )
            .unwrap();
        let instance = owner.authority_instance().unwrap();
        let key = pki.key(1);
        let certificate = pki.chain(1);
        let mut tls = Zeroizing::new(local.octets().to_vec());
        for value in [certificate, &key] {
            tls.extend_from_slice(&(value.len() as u32).to_be_bytes());
        }
        tls.extend_from_slice(certificate);
        tls.extend_from_slice(&key);
        let mut challenges = EmailChallenges::new(deployment).unwrap();
        let mail = Mailbox::default();
        let additional_recipient = std::env::var("EKDYS_TEST_REGISTRATION_MAILBOX")
            .ok()
            .inspect(|mailbox| assert!(ekdys_peer::account::email::valid_mailbox(mailbox)));
        let mailer = VerificationMailer::with_transport(Capture {
            inbox: mail.clone(),
            additional_recipient,
        });
        let mut transport = PasswordServer::read_local(&mut tls.as_slice()).unwrap();
        if let Some(source) = additional_source {
            transport = transport.with_additional_source(source).unwrap();
        }
        let directory = Arc::new(Mutex::new(owner));
        let selected = directory.clone();
        let task = std::thread::spawn(move || {
            let stopping = || cancelled.load(Ordering::Acquire);
            let control = MailControl::new(expires, &cancelled);
            let registration_deadline = expires.min(Instant::now() + Duration::from_secs(1800));
            let mut registration = Service::supervised_registration(
                registration_listener,
                transport.clone(),
                registration_deadline,
                &stopping,
                Service::MAX_DEPLOYMENT_ACCEPTED,
            )
            .unwrap();
            let directory = &*selected;
            std::thread::scope(|scope| {
                let logins = if additional_source.is_some() { 2 } else { 1 };
                for _ in 0..logins {
                    scope.spawn(|| {
                        serve_logins(directory, &login_listener, &transport, &control, &cancelled)
                    });
                }
                let mail_control = MailControl::new(registration_deadline, &cancelled);
                while !stopping() && Instant::now() < registration_deadline {
                    let result = UserDirectory::serve_shared_registration(
                        directory,
                        &mut registration,
                        &mut challenges,
                        &mailer,
                        &approvals,
                        &mail_control,
                        |_, _| Ok(()),
                    );
                    if let Err(code) = result
                        && !stopping()
                        && Instant::now() < registration_deadline
                        && !email_workflow_rejected(code)
                        && !matches!(code, "peer_deadline_exceeded" | "peer_cancelled")
                    {
                        cancelled.store(true, Ordering::Release);
                        panic!("registration fixture: {code}");
                    }
                }
                registration.close().unwrap();
            });
        });
        Self {
            login,
            registration,
            instance,
            directory: Some(directory),
            expires,
            mail,
            stop,
            task: Some(task),
        }
    }

    pub(super) fn publish_services(&self, administrator: services::AdministratorService) {
        let selection = services::Services {
            registration: Some(services::Service {
                authority: self.instance.clone(),
                port: self.registration.port(),
                mail_configured: true,
                approval_required: None,
            }),
            administrator: Some(administrator),
        };
        let bytes = serde_json::to_vec(&selection).unwrap();
        let selection = services::Services::parse(&bytes, self.login.port()).unwrap();
        self.directory
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .publish_services(selection, None, &MailControl::new(self.expires, &self.stop))
            .unwrap();
    }

    pub(super) fn read_mail(&self, peer: &mut UnixStream) {
        let inbox = self.mail.lock().unwrap();
        let _ = peer.write_all(inbox.as_deref().map_or(b"null", |mail| mail.as_slice()));
    }

    pub(super) fn join(mut self) {
        self.stop.store(true, Ordering::Release);
        self.task.take().unwrap().join().unwrap();
        Arc::into_inner(self.directory.take().unwrap())
            .unwrap()
            .into_inner()
            .unwrap()
            .close()
            .unwrap();
    }
}

impl Drop for Accounts {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

fn serve_logins(
    directory: &Mutex<UserDirectory>,
    listener: &Listener,
    transport: &PasswordServer,
    control: &MailControl<'_>,
    cancelled: &AtomicBool,
) {
    let stopping = || cancelled.load(Ordering::Acquire);
    let expires = control.deadline();
    while !stopping() && Instant::now() < expires {
        let mut ready = [PollFd::new(listener.as_fd(), PollFlags::POLLIN)];
        if poll(&mut ready, 100u16).unwrap() == 0 {
            continue;
        }
        let lifetime = live::Lifetime::new(Instant::now());
        lifetime.cap(expires);
        let network = Control::for_live(&lifetime, &stopping);
        let result = UserDirectory::serve_shared_password_session(
            directory,
            listener,
            transport.clone(),
            &network,
            control,
        );
        if let Err(code) = result
            && !stopping()
            && Instant::now() < expires
            && !password_workflow_rejected(code)
        {
            cancelled.store(true, Ordering::Release);
            panic!("ordinary login fixture: {code}");
        }
    }
}

struct Capture {
    inbox: Mailbox,
    additional_recipient: Option<String>,
}
impl MailTransport for Capture {
    fn challenge_limits(&self) -> Result<MailLimits, &'static str> {
        Ok(MailLimits::default())
    }
    fn verification_mailbox(
        &self,
        _: &[u8; 32],
        recipient: &str,
        _: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        Ok(Zeroizing::new(
            ring::digest::digest(&ring::digest::SHA256, recipient.as_bytes())
                .as_ref()
                .try_into()
                .unwrap(),
        ))
    }
    fn reserve_verification(
        &self,
        _: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        control.check().map_err(|_| "fixture_cancelled")
    }
    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        control.check().map_err(|_| SubmissionError::Unknown)?;
        if !message.recipient().ends_with("@example.test")
            && self.additional_recipient.as_deref() != Some(message.recipient())
        {
            return Err(SubmissionError::NotSubmitted);
        }
        let code = message
            .text()
            .split_once('：')
            .unwrap()
            .1
            .split_once('\n')
            .unwrap()
            .0;
        *self.inbox.lock().unwrap() = Some(Zeroizing::new(
            serde_json::to_vec(&serde_json::json!({"code":code})).unwrap(),
        ));
        Ok(())
    }
}
