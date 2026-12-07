use vaeljs_std::os_facades::{keyring, service};

#[test]
fn os_facades_service_validation_and_availability() {
    let _avail = service::is_available();
    assert!(matches!(
        service::status(service::ServiceScope::System, "-bad"),
        Err(service::ServiceError::InvalidInput(_))
    ));
    assert!(matches!(
        service::start(service::ServiceScope::System, "a..b"),
        Err(service::ServiceError::InvalidInput(_))
    ));
    assert!(matches!(
        service::stop(service::ServiceScope::System, "foo;bar"),
        Err(service::ServiceError::InvalidInput(_))
    ));

    if !service::is_available() {
        let res = service::list(service::ServiceScope::System);
        assert!(res.is_err());
    }
}

#[test]
fn os_facades_keyring_validation_and_availability() {
    let _avail = keyring::is_available();
    assert!(matches!(
        keyring::get_secret("", "acct", None),
        Err(keyring::KeyringError::InvalidInput(_))
    ));
    assert!(matches!(
        keyring::save_secret("svc", "bad\0acct", b"secret", None),
        Err(keyring::KeyringError::InvalidInput(_))
    ));
    assert!(matches!(
        keyring::save_secret("svc", "acct", &vec![b'x'; 1024 * 1024 + 1], None),
        Err(keyring::KeyringError::LimitExceeded(_))
    ));

    if !keyring::is_available() {
        let res = keyring::get_secret("svc", "acct", None);
        assert!(res.is_err());
    }
}
