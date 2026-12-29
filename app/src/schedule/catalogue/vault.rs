//! Explicit opt-in only. The target and Windows username never contain account data.
use super::{Result, Settings, access, discos, keeptrack, space_track};
use keyring_core::{Entry, Error, api::CredentialStoreApi};
use std::collections::HashMap;
use windows_native_keyring_store::Store;

const KEEPTRACK: (&str, &[&str]) = ("keeptrack", &[keeptrack::KEY]);
const TRACK: (&str, &[&str]) = ("space-track", &[space_track::USER, space_track::PASS]);
const DISCOS: (&str, &[&str]) = ("discos", &[discos::KEY]);
const GROUPS: [(&str, &[&str]); 3] = [TRACK, KEEPTRACK, DISCOS];

pub(super) fn load_discos(settings: &mut Settings) -> Result<()> {
    if !access::present(settings, discos::KEY) {
        read(&entry(DISCOS.0)?, DISCOS.1, settings)?;
    }
    Ok(())
}

fn entry(name: &str) -> Result<Entry> {
    let target = format!("SpaceSafety/catalogue/{name}");
    Store::new()
        .and_then(|store| {
            store.build(
                "SpaceSafety",
                name,
                Some(&HashMap::from([
                    ("target", target.as_str()),
                    ("persistence", "local"),
                ])),
            )
        })
        .map_err(|_| "Windows Credential Manager unavailable".into())
}

fn read(e: &Entry, keys: &[&'static str], s: &mut Settings) -> Result<()> {
    if keys.iter().any(|k| access::present(s, k)) {
        return Ok(());
    }
    let bytes = match e.get_secret() {
        Ok(data) => data,
        Err(Error::NoEntry) => return Ok(()),
        Err(_) => return Err("cannot read Windows credential".into()),
    };
    let values: Vec<String> =
        serde_json::from_slice(&bytes).map_err(|_| "invalid Windows credential")?;
    if values.len() != keys.len()
        || values
            .iter()
            .any(|v| v.trim().is_empty() || v.chars().any(char::is_control))
    {
        return Err("invalid Windows credential".into());
    }
    for (&key, value) in keys.iter().zip(values) {
        s.set_vault_value(key, value);
    }
    Ok(())
}

fn write(e: &Entry, keys: &[&'static str], s: &Settings) -> Result<()> {
    if !keys
        .iter()
        .all(|k| s.origin(k) == "temporary" && access::present(s, k))
    {
        return Ok(());
    }
    let values = keys
        .iter()
        .map(|k| s.get(k))
        .collect::<Option<Vec<_>>>()
        .ok_or("incomplete credential")?;
    let data = serde_json::to_vec(&values)?;
    e.set_secret(&data)
        .map_err(|_| "cannot save Windows credential")?;
    Ok(())
}

pub(super) fn load_keeptrack(settings: &mut Settings) -> Result<()> {
    if !access::present(settings, keeptrack::KEY) {
        read(&entry(KEEPTRACK.0)?, KEEPTRACK.1, settings)?;
    }
    Ok(())
}
pub(super) fn load_track(settings: &mut Settings) -> Result<()> {
    if !TRACK.1.iter().any(|key| access::present(settings, key)) {
        read(&entry(TRACK.0)?, TRACK.1, settings)?;
    }
    Ok(())
}
pub(super) fn load(settings: &mut Settings) -> Result<()> {
    for (name, keys) in GROUPS {
        read(&entry(name)?, keys, settings)?;
    }
    Ok(())
}
pub(super) fn save(settings: &Settings) -> Result<()> {
    for (name, keys) in GROUPS {
        if keys.iter().any(|k| settings.origin(k) == "temporary") {
            if keys.iter().all(|k| settings.origin(k) == "temporary") {
                write(&entry(name)?, keys, settings)?;
                eprintln!("Saved locally: {name}");
            } else {
                eprintln!("Partial configuration: {name} is session-only.");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "uses an isolated Windows Credential Manager test target"]
    fn local_vault_roundtrip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let name = format!(
            "test-{}-{}",
            std::process::id(),
            tmp.path().file_name().unwrap().to_string_lossy()
        );
        let e = entry(&name)?;
        assert!(matches!(e.get_secret(), Err(Error::NoEntry)));
        struct Cleanup<'a>(&'a Entry);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete_credential();
            }
        }
        let guard = Cleanup(&e);
        let keys = ["SS_TEST_VAULT_USER_237", "SS_TEST_VAULT_PASS_237"];
        let mut a = Settings::default();
        read(&e, &keys, &mut a)?;
        a.temporary(keys[0], "fixture-user".into());
        write(&e, &keys, &a)?;
        assert!(matches!(e.get_secret(), Err(Error::NoEntry)));
        a.temporary(keys[1], "测试!fixture=".into());
        write(&e, &keys, &a)?;
        let reopened = entry(&name)?;
        assert_eq!(
            reopened
                .get_attributes()
                .map_err(|_| "attributes unavailable")?["persistence"],
            "Local"
        );
        let mut b = Settings::default();
        read(&reopened, &keys, &mut b)?;
        for key in keys {
            assert_eq!(b.origin(key), "windows_vault");
            assert!(b.get(key) == a.get(key));
        }
        let mut mixed = Settings::default();
        mixed.temporary(keys[0], "different".into());
        read(&e, &keys, &mut mixed)?;
        assert!(mixed.get(keys[1]).is_none());
        assert!(read(&e, &keys[..1], &mut Settings::default()).is_err());
        drop(guard);
        assert!(matches!(e.get_secret(), Err(Error::NoEntry)));
        Ok(())
    }
}
