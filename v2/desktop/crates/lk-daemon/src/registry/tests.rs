#![allow(clippy::unwrap_used)]

use super::*;
use crate::{SystemClock, identity::tests::FAIL_DIR_SYNC};
use std::net::Ipv4Addr;

const PHONE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20));

/// A registry in `dir` that trusts these phones, for tests of other modules.
pub(crate) fn trusting(dir: &Path, phones: &[&str]) -> Arc<Registry> {
    let registry = open(dir);
    for phone in phones {
        registry.pair((*phone).into(), "Phone".into(), || ()).unwrap();
    }
    registry
}

fn open(dir: &Path) -> Arc<Registry> {
    Arc::new(Registry::load(dir.join("paired-phones.json"), Change::new(), Arc::new(SystemClock)).unwrap())
}

fn perms(registry: &Registry) -> Perms {
    registry.snapshot()[0].perms
}

#[test]
fn pairing_again_keeps_what_the_user_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let registry = trusting(dir.path(), &[PHONE]);
    registry.set_perm(PHONE, Perm::Terminals, false, || ()).unwrap();
    registry.pair(PHONE.into(), "New name".into(), || ()).unwrap();
    for registry in [&registry, &open(dir.path())] {
        assert_eq!(registry.name(PHONE).as_deref(), Some("New name"));
        assert_eq!(perms(registry), Perms { terminals: false, ..Perms::default() });
        assert!(registry.grant(PHONE, Perm::Terminals).is_err());
    }
    registry.unpair(PHONE, None, || ()).unwrap();
    registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
    assert_eq!(perms(&registry), Perms::default());
}

#[test]
fn a_replaced_connection_cannot_unpair() {
    let dir = tempfile::tempdir().unwrap();
    let registry = trusting(dir.path(), &[PHONE]);
    let old = registry.register(PHONE.into(), Role::Control, LAN).unwrap();
    // The old connection has read its `unpair`, and a worker is about to carry it out.
    let token = old.token();
    let new = registry.register(PHONE.into(), Role::Control, LAN).unwrap();
    registry.unpair(PHONE, Some(token), || panic!("nothing may be cleaned up")).unwrap();
    assert!(registry.grant(PHONE, Perm::Files).is_ok() && new.permissions().is_ok());
    assert!(old.with_permission(Perm::Files, || ()).is_err() && old.grant(Perm::Files).is_err());
    // The same after its connection has ended.
    drop(old);
    registry.unpair(PHONE, Some(token), || panic!("nothing may be cleaned up")).unwrap();

    let mut cleaned = false;
    registry.unpair(PHONE, Some(new.token()), || cleaned = true).unwrap();
    assert!(cleaned && registry.snapshot().is_empty() && new.permissions().is_err());
    assert_eq!(*new.close.borrow(), Some(Close::Revoked));
}

#[test]
fn a_grant_ends_with_every_change_that_concerns_it() {
    let dir = tempfile::tempdir().unwrap();
    let registry = trusting(dir.path(), &[PHONE]);
    let grant = || registry.grant(PHONE, Perm::Files).unwrap();

    let before = grant();
    registry.set_perm(PHONE, Perm::Notifications, false, || ()).unwrap();
    assert_eq!(before.run(|| 1), Some(1), "another permission does not matter");
    registry.set_perm(PHONE, Perm::Files, false, || assert_eq!(before.run(|| ()), None)).unwrap();
    registry.set_perm(PHONE, Perm::Files, true, || ()).unwrap();
    assert_eq!(before.run(|| ()), None, "switching it on again does not revive old work");

    let before = grant();
    registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
    assert_eq!(before.run(|| ()), None);

    let before = grant();
    registry.unpair(PHONE, None, || ()).unwrap();
    registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
    assert_eq!(before.run(|| ()), None);
    assert_eq!(grant().run(|| ()), Some(()));
}

#[test]
fn memory_follows_the_file_when_only_the_last_sync_fails() {
    let dir = tempfile::tempdir().unwrap();
    let registry = trusting(dir.path(), &[PHONE]);
    FAIL_DIR_SYNC.set(true);
    registry.set_perm(PHONE, Perm::Terminals, false, || ()).unwrap();
    registry.set_perm(PHONE, Perm::Files, false, || ()).unwrap();
    registry.set_perm(PHONE, Perm::Files, true, || ()).unwrap();
    assert_eq!(perms(&registry), Perms { terminals: false, ..Perms::default() });
    assert_eq!(perms(&open(dir.path())), perms(&registry));
    registry.unpair(PHONE, None, || ()).unwrap();
    assert!(registry.snapshot().is_empty() && open(dir.path()).snapshot().is_empty());
    registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
    assert_eq!((registry.snapshot().len(), open(dir.path()).snapshot().len()), (1, 1));
}

#[test]
fn a_full_disk_never_leaves_more_rights_than_before() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("config");
    fs::create_dir(&home).unwrap();
    let registry = trusting(&home, &[PHONE]);
    registry.set_perm(PHONE, Perm::Files, false, || ()).unwrap();
    // Nothing can be written any more.
    let away = dir.path().join("away");
    fs::rename(&home, &away).unwrap();
    assert!(registry.set_perm(PHONE, Perm::Files, true, || ()).is_err());
    assert!(registry.set_perm(PHONE, Perm::Terminals, false, || ()).is_err());
    assert_eq!(perms(&registry), Perms { notifications: true, files: false, terminals: false });
    assert!(registry.pair("b".repeat(64), "Other".into(), || ()).is_err());
    assert_eq!(registry.snapshot().len(), 1);

    fs::rename(&away, &home).unwrap();
    // Asking again saves it, although it is off already.
    registry.set_perm(PHONE, Perm::Terminals, false, || ()).unwrap();
    assert_eq!(perms(&open(&home)), perms(&registry));
}

/// A phone that was removed while the disk was full must not come back with the next start.
#[test]
fn a_removal_that_could_not_be_saved_stays_visible_until_it_is() {
    let nothing = Perms { notifications: false, files: false, terminals: false };
    for again in ["the user", "the daemon", "another change"] {
        let dir = tempfile::tempdir().unwrap();
        let (home, away) = (dir.path().join("config"), dir.path().join("away"));
        fs::create_dir(&home).unwrap();
        let other = "b".repeat(64);
        let registry = trusting(&home, &[PHONE, &other]);
        let connection = registry.register(PHONE.into(), Role::Control, LAN).unwrap();
        fs::rename(&home, &away).unwrap();
        for _ in 0..2 {
            assert!(registry.unpair(PHONE, None, || ()).is_err(), "it did not say that this is not saved");
            // Out at once all the same, but the user can see that something is left to do.
            assert_eq!(*connection.close.borrow(), Some(Close::Unpair));
            assert!(registry.register(PHONE.into(), Role::Control, LAN).is_err());
            assert!(registry.grant(PHONE, Perm::Files).is_err() && registry.name(PHONE).is_none());
            let phones = registry.snapshot();
            assert_eq!((phones.len(), phones[0].id.as_str(), phones[0].perms), (2, PHONE, nothing));
            assert!(registry.is_unsaved() && !phones[0].online);
            assert!(phones[0].unsaved && !phones[1].unsaved);
        }
        registry.save_again();
        assert!(registry.is_unsaved());

        fs::rename(&away, &home).unwrap();
        assert_eq!(open(&home).snapshot().len(), 2, "this is what a restart would have trusted");
        match again {
            "the user" => registry.unpair(PHONE, None, || ()).unwrap(),
            "the daemon" => registry.save_again(),
            _ => registry.set_perm(&other, Perm::Files, false, || ()).unwrap(),
        }
        for registry in [&registry, &open(&home)] {
            assert_eq!(registry.snapshot().iter().map(|phone| &phone.id).collect::<Vec<_>>(), [&other], "{again}");
            assert!(!registry.is_unsaved() && registry.unpair(PHONE, None, || ()).is_err());
        }
        // It was removed, so a new pairing starts with everything on.
        registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
        assert_eq!(perms(&registry), Perms::default());
    }
}

#[test]
fn a_damaged_or_foreign_list_trusts_nobody_and_is_kept() {
    let phone = |id: &str, name: &str| format!(r#"{{"id":"{id}","name":"{name}","perms":{{}}}}"#);
    let twice = format!("[{0},{0}]", phone(PHONE, "Phone"));
    let damaged =
        ["{", "", &twice, &format!("[{}]", phone("../x", "Phone")), &format!("[{}]", phone(PHONE, "two\\nlines"))];
    for contents in damaged {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("paired-phones.json"), contents).unwrap();
        let registry = open(dir.path());
        assert!(registry.snapshot().is_empty());
        registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("paired-phones.json.damaged")).unwrap(), contents);
        assert_eq!(open(dir.path()).snapshot().len(), 1);
    }

    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("paired-phones.json");
    trusting(dir.path(), &[PHONE]);
    fs::set_permissions(&list, std::os::unix::fs::PermissionsExt::from_mode(0o666)).unwrap();
    assert!(open(dir.path()).snapshot().is_empty(), "anybody could have written this");

    let dir = tempfile::tempdir().unwrap();
    let elsewhere = dir.path().join("elsewhere");
    fs::write(&elsewhere, format!("[{}]", phone(PHONE, "Phone"))).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.path().join("paired-phones.json")).unwrap();
    assert!(open(dir.path()).snapshot().is_empty(), "links are not followed");
}

#[test]
fn old_connections_make_room_and_control_always_fits() {
    let dir = tempfile::tempdir().unwrap();
    let registry = trusting(dir.path(), &[PHONE]);
    let connect = |role| registry.register(PHONE.into(), role, LAN).unwrap();
    let closed = |session: &Session| *session.close.borrow() == Some(Close::Replaced);

    let files: Vec<_> = (0..=MAX_FILE_CONNECTIONS).map(|_| connect(Role::File)).collect();
    assert!(closed(&files[0]) && !files[1..].iter().any(closed));
    let terms: Vec<_> = (0..MAX_CONNECTIONS).map(|_| connect(Role::Term)).collect();
    let open = files.iter().chain(&terms).filter(|session| !closed(session)).count();
    assert_eq!(open, MAX_CONNECTIONS - 1);
    let control = connect(Role::Control);
    let again = connect(Role::Control);
    assert!(closed(&control) && !closed(&again));
    assert!(registry.snapshot()[0].online);
    drop(again);
    assert!(!registry.snapshot()[0].online);
}

#[test]
fn a_message_is_either_sent_or_taken_back() {
    let message = || Outgoing::new(Control::Bye, None);
    let (outgoing, recall) = message();
    assert!(recall.take_back() && outgoing.claim().is_none());
    let (outgoing, recall) = message();
    assert!(outgoing.claim().is_some() && !recall.take_back());
}
