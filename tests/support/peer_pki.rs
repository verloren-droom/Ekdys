#![allow(dead_code)]
//! Shared synthetic loopback PKI. No production trust or credentials.
use ekdys_peer::{Pairing, Reference, Revocations};
use rustls::{
    pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use zeroize::Zeroizing;
pub const SCOPE: &str = "dev.ekdys.peer";

fn openssl() -> Command {
    Command::new(std::env::var_os("EKDYS_TEST_OPENSSL").unwrap_or_else(|| "openssl".into()))
}

pub struct Pki {
    path: PathBuf,
    pub root: Vec<u8>,
    pub other_root: Vec<u8>,
    pub crls: Vec<u8>,
    pub(crate) chain: Vec<Vec<u8>>,
    pub(crate) keys: Vec<Vec<u8>>,
}
impl Pki {
    pub fn new() -> Self {
        Self::create(false)
    }
    pub fn with_intermediate() -> Self {
        Self::create(true)
    }
    fn create(intermediate: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-peer-pki-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let run = |args: &[&str]| {
            let output = openssl().args(args).current_dir(&path).output().unwrap();
            assert!(
                output.status.success(),
                "synthetic PKI command failed: {:?}",
                output.stderr
            );
        };
        let request_options = [
            "-config",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/tls/openssl.cnf"
            ),
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-pkeyopt",
            "ec_param_enc:named_curve",
            "-nodes",
        ];
        let request = |mode, fields: &[&str]| {
            let mut arguments = vec!["req", mode];
            arguments.extend(request_options);
            arguments.extend_from_slice(fields);
            run(&arguments);
        };
        for root in ["root", "other"] {
            request(
                "-x509",
                &[
                    "-keyout",
                    &format!("{root}.key"),
                    "-out",
                    &format!("{root}.pem"),
                    "-subj",
                    &format!("/CN=synthetic-{root}"),
                    "-days",
                    "2",
                    "-addext",
                    "basicConstraints=critical,CA:TRUE",
                    "-addext",
                    "keyUsage=critical,keyCertSign,cRLSign",
                ],
            );
        }
        if intermediate {
            request(
                "-new",
                &[
                    "-keyout",
                    "intermediate.key",
                    "-out",
                    "intermediate.csr",
                    "-subj",
                    "/CN=synthetic-intermediate",
                ],
            );
            fs::write(path.join("ca.ext"), "basicConstraints=critical,CA:TRUE,pathlen:0\nkeyUsage=critical,keyCertSign,cRLSign\n").unwrap();
            run(&[
                "x509",
                "-req",
                "-sha256",
                "-in",
                "intermediate.csr",
                "-CA",
                "root.pem",
                "-CAkey",
                "root.key",
                "-CAcreateserial",
                "-out",
                "intermediate.pem",
                "-days",
                "2",
                "-extfile",
                "ca.ext",
            ]);
        }
        fs::write(path.join("leaf.ext"),"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:peer.ekdys.test\n").unwrap();
        let mut chain = Vec::new();
        let mut keys = Vec::new();
        for n in 0..3 {
            request(
                "-new",
                &[
                    "-keyout",
                    &format!("{n}.key"),
                    "-out",
                    &format!("{n}.csr"),
                    "-subj",
                    &format!("/CN=synthetic-peer-{n}"),
                ],
            );
            run(&[
                "x509",
                "-req",
                "-sha256",
                "-in",
                &format!("{n}.csr"),
                "-CA",
                if intermediate {
                    "intermediate.pem"
                } else {
                    "root.pem"
                },
                "-CAkey",
                if intermediate {
                    "intermediate.key"
                } else {
                    "root.key"
                },
                "-CAcreateserial",
                "-out",
                &format!("{n}.pem"),
                "-days",
                "2",
                "-extfile",
                "leaf.ext",
            ]);
            let mut certificates = fs::read(path.join(format!("{n}.pem"))).unwrap();
            if intermediate {
                certificates.extend(fs::read(path.join("intermediate.pem")).unwrap());
            }
            chain.push(certificates);
            keys.push(fs::read(path.join(format!("{n}.key"))).unwrap());
        }
        let mut pki = Self {
            crls: Vec::new(),
            root: fs::read(path.join("root.pem")).unwrap(),
            other_root: fs::read(path.join("other.pem")).unwrap(),
            path,
            chain,
            keys,
        };
        pki.crls = pki.issue_crl("root", None, false);
        if intermediate {
            pki.crls.extend(pki.issue_crl("intermediate", None, false));
        }
        pki
    }
    /// OpenSSL's CA fixture owns these synthetic issuer keys and private files.
    /// A fresh database per case prevents one test's revocation from affecting another.
    pub fn issue_crl(&self, issuer: &str, revoked: Option<&str>, expired: bool) -> Vec<u8> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let label = format!("crl-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        fs::write(self.path.join(format!("{label}.index")), "").unwrap();
        fs::write(self.path.join(format!("{label}.number")), "01\n").unwrap();
        let configuration = format!(
            "[ca]\ndefault_ca=issuer\n[issuer]\ndatabase={label}.index\nnew_certs_dir=.\ncertificate={issuer}.pem\nprivate_key={issuer}.key\ncrlnumber={label}.number\ndefault_md=sha256\ndefault_crl_days=1\npolicy=policy\n[policy]\ncommonName=supplied\n"
        );
        fs::write(self.path.join(format!("{label}.cnf")), configuration).unwrap();
        let run = |args: &[&str]| {
            let output = openssl()
                .args(args)
                .current_dir(&self.path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "synthetic CRL command: {:?}",
                output.stderr
            );
        };
        let config = format!("{label}.cnf");
        if let Some(certificate) = revoked {
            run(&["ca", "-batch", "-config", &config, "-revoke", certificate]);
        }
        let output = format!("{label}.pem");
        let mut arguments = vec![
            "ca", "-batch", "-config", &config, "-gencrl", "-out", &output,
        ];
        if expired {
            arguments.extend([
                "-crl_lastupdate",
                "20010101000000Z",
                "-crl_nextupdate",
                "20010102000000Z",
            ]);
        }
        run(&arguments);
        fs::read(self.path.join(output)).unwrap()
    }
    pub fn bad_crl_signature(&self) -> Vec<u8> {
        let mut der = CertificateRevocationListDer::from_pem_slice(&self.crls)
            .unwrap()
            .to_vec();
        *der.last_mut().unwrap() ^= 1;
        fs::write(self.path.join("bad-crl.der"), der).unwrap();
        let output = openssl()
            .args([
                "crl",
                "-inform",
                "DER",
                "-in",
                "bad-crl.der",
                "-out",
                "bad-crl.pem",
            ])
            .current_dir(&self.path)
            .output()
            .unwrap();
        assert!(output.status.success());
        fs::read(self.path.join("bad-crl.pem")).unwrap()
    }
    pub fn with_crls(
        &self,
        local: usize,
        remote: usize,
        crls: &[u8],
    ) -> Result<Pairing, &'static str> {
        Pairing::new(
            Reference::new(&self.pin(remote), SCOPE)?,
            &self.root,
            &self.chain[local],
            Zeroizing::new(self.keys[local].clone()),
            Revocations::new(&hash(crls), crls)?,
        )
    }
    pub fn chain(&self, n: usize) -> &[u8] {
        &self.chain[n]
    }
    pub fn key(&self, n: usize) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.keys[n].clone())
    }
    pub fn record_path(&self, label: &str) -> PathBuf {
        let directory = self.path.join(label);
        fs::create_dir(&directory).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        directory.join("peer.enc")
    }
    pub fn pin(&self, n: usize) -> String {
        let cert = CertificateDer::from_pem_slice(&self.chain[n]).unwrap();
        ekdys_core::encoding::encode_hex(
            ring::digest::digest(&ring::digest::SHA256, &cert).as_ref(),
        )
    }
    pub fn pair(&self, local: usize, remote: usize, scope: &str) -> Pairing {
        self.with_reference(
            local,
            Reference::new(&self.pin(remote), scope).unwrap(),
            &self.root,
        )
    }
    pub fn with_reference(&self, local: usize, reference: Reference, roots: &[u8]) -> Pairing {
        Pairing::new(
            reference,
            roots,
            &self.chain[local],
            Zeroizing::new(self.keys[local].clone()),
            Revocations::new(&hash(&self.crls), &self.crls).unwrap(),
        )
        .unwrap()
    }
    pub fn server_config(&self, n: usize) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(&self.root).unwrap())
            .unwrap();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .with_crls(
                    CertificateRevocationListDer::pem_slice_iter(&self.crls)
                        .collect::<Result<Vec<_>, _>>()
                        .unwrap(),
                )
                .enforce_revocation_expiration()
                .build()
                .unwrap();
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(&self.chain[n]).unwrap()],
                PrivateKeyDer::from_pem_slice(&self.keys[n]).unwrap(),
            )
            .unwrap();
        config.alpn_protocols = vec![b"ekdys-peer/1".to_vec()];
        Arc::new(config)
    }
}
impl Drop for Pki {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}
pub fn hash(bytes: &[u8]) -> String {
    ekdys_core::encoding::encode_hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}
