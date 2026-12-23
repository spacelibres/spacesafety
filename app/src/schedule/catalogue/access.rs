use super::*;
use space_track::{PASS, USER};
use std::io::{self, IsTerminal};

pub(super) fn present(settings: &Settings, key: &str) -> bool {
    settings.get(key).is_some_and(|v| !v.trim().is_empty())
}
pub(super) fn status(s: &Settings) -> Value {
    json!({
        "space_track":{"configured":space_track::configured(s),"user":s.origin(USER),"password":s.origin(PASS)},
        "keeptrack":{"configured":present(s,keeptrack::KEY),"key":s.origin(keeptrack::KEY)},
        "discos":{"configured":present(s,discos::KEY),"token":s.origin(discos::KEY)}
    })
}

pub(super) fn prompt(s: &mut Settings, save: bool) -> Result<()> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal() && io::stdout().is_terminal()) {
        return Err("catalogue --prompt requires an interactive terminal".into());
    }
    if save {
        eprintln!(
            "Windows Credential Manager: new entries will be saved locally. Input hidden. Enter to skip."
        );
    } else {
        eprintln!("Session only. Input hidden. Enter to skip.");
    }
    fill(s, |label| {
        rpassword::prompt_password(label).map_err(|_| "credential input cancelled".into())
    })
}

fn fill(s: &mut Settings, mut ask: impl FnMut(&str) -> Result<String>) -> Result<()> {
    let mut read = |label: &str| -> Result<Option<String>> {
        let value = ask(label)?;
        if value.trim().is_empty() {
            return Ok(None);
        }
        if value.chars().any(char::is_control) {
            return Err("invalid credential input".into());
        }
        Ok(Some(value))
    };
    if !space_track::configured(s) {
        let user = if present(s, USER) {
            None
        } else {
            read("Space-Track email > ")?
        };
        if (user.is_some() || present(s, USER))
            && let Some(pass) = read("Space-Track password > ")?
        {
            if let Some(user) = user {
                s.temporary(USER, user);
            }
            s.temporary(PASS, pass);
        }
    }
    for (key, label) in [
        (keeptrack::KEY, "KeepTrack API key > "),
        (discos::KEY, "DISCOS token > "),
    ] {
        if !present(s, key)
            && let Some(value) = read(label)?
        {
            s.temporary(key, value.trim().to_owned());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty() -> Settings {
        let mut s = Settings::default();
        for key in [USER, PASS, keeptrack::KEY, discos::KEY] {
            s.temporary(key, String::new())
        }
        s
    }
    #[test]
    fn paired_input_and_skips() -> Result<()> {
        let mut s = empty();
        s.temporary(PASS, "fixture-old".into());
        let mut input = ["fixture-user", "  ", "", " fixture-token "].into_iter();
        fill(&mut s, |_| Ok(input.next().unwrap().into()))?;
        assert!(s.get(USER).is_none());
        assert!(!space_track::configured(&s));
        assert!(s.get(keeptrack::KEY).is_none());
        assert_eq!(s.get(discos::KEY).as_deref(), Some("fixture-token"));
        let mut input = ["fixture-user", "fixture=pass!", "fixture-key"].into_iter();
        fill(&mut s, |_| Ok(input.next().unwrap().into()))?;
        assert_eq!(s.get(PASS).as_deref(), Some("fixture=pass!"));
        assert!(space_track::Session::new(&s).is_some());
        fill(&mut s, |_| panic!("already configured"))?;
        assert!(!status(&s).to_string().contains("fixture"));
        Ok(())
    }
    #[test]
    fn missing_password_and_cancel() -> Result<()> {
        let mut s = empty();
        s.temporary(USER, "fixture-account".into());
        assert!(fill(&mut s, |_| Err("cancelled".into())).is_err());
        let mut input = ["fixture-pass", "", ""].into_iter();
        fill(&mut s, |_| Ok(input.next().unwrap().into()))?;
        assert_eq!(s.get(USER).as_deref(), Some("fixture-account"));
        assert!(space_track::configured(&s));
        Ok(())
    }
}
