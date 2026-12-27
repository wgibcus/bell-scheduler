use std::{
    fs, io,
    net::Ipv4Addr,
    path::{Path, PathBuf},

};

pub(crate) fn certificate_folder(settings: &Path) -> PathBuf {
    settings.with_file_name("Browser HTTPS certificate")
}

pub(crate) fn config(addresses: &[Ipv4Addr], settings: &Path) -> io::Result<rustls::ServerConfig> {
    let authority = authority(settings)?.canonicalize()?;
    let export = certificate_folder(settings);
    fs::create_dir_all(&export)?;
    let public = fs::read(authority.join("root.cer"))?;
    let export_file = export.join("Bell Scheduler.cer");
    if fs::read(&export_file).ok().as_deref() != Some(public.as_slice()) {
        let mut file = tempfile::NamedTempFile::new_in(&export)?;
        io::Write::write_all(&mut file, &public)?;
        file.persist(export_file)?;
    }

    let temp = tempfile::tempdir()?;
    if !crate::helper("cert").arg(authority).arg(temp.path()).args(addresses.iter().map(ToString::to_string)).status()?.success(){return Err(io::Error::other("HTTPS certificate generation failed"));}
    let cert = rustls::pki_types::CertificateDer::from(fs::read(temp.path().join("server.der"))?);
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(fs::read(temp.path().join("key.der"))?);
    rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .map_err(io::Error::other)
}

fn authority(settings: &Path) -> io::Result<PathBuf> {
    let authority = settings.with_file_name(".browser-https");
    if authority.is_dir() {
        return Ok(authority);
    }
    let parent = authority
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    // Generate the identity in a private directory and publish it atomically.
    let temp = tempfile::tempdir_in(parent)?;
    if !crate::helper("root").arg(temp.path()).status()?.success(){return Err(io::Error::other("HTTPS setup failed"));}
    if let Err(error) = fs::rename(temp.path(), &authority) {
        if !authority.is_dir() {
            return Err(error);
        }
    }
    Ok(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_reuses_the_same_trust_certificate_when_the_address_changes() {
        let folder = tempfile::tempdir().unwrap();
        let settings = folder.path().join("desktop-settings.json");
        let cert = certificate_folder(&settings).join("Bell Scheduler.cer");
        config(&[Ipv4Addr::new(192, 0, 2, 17)], &settings).unwrap();
        let first = fs::read(&cert).unwrap();
        let address = Ipv4Addr::new(192, 0, 2, 18);
        let server_config = config(&[Ipv4Addr::LOCALHOST, address], &settings).unwrap();
        assert_eq!(fs::read(cert).unwrap(), first);

        let mut roots = rustls::RootCertStore::empty();
        roots.add(first.into()).unwrap();
        let client_config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let mut client = rustls::ClientConnection::new(
            client_config.into(),
            rustls::pki_types::ServerName::IpAddress(std::net::IpAddr::V4(address).into()),
        )
        .unwrap();
        let mut server = rustls::ServerConnection::new(server_config.into()).unwrap();
        for _ in 0..8 {
            let mut wire = Vec::new();
            client.write_tls(&mut wire).unwrap();
            server.read_tls(&mut wire.as_slice()).unwrap();
            server.process_new_packets().unwrap();
            wire.clear();
            server.write_tls(&mut wire).unwrap();
            client.read_tls(&mut wire.as_slice()).unwrap();
            client.process_new_packets().unwrap();
            if !client.is_handshaking() && !server.is_handshaking() {
                return;
            }
        }
        panic!("HTTPS handshake did not finish");
    }
}
