//! Restrict automatic suggestions to unique complete names or initials.
//! NASA catalogue membership and a local resource are required in both workspaces.
use super::*;
use std::collections::{HashMap, HashSet};

pub(in crate::http::web) const SCRIPT: &str = r#"<script defer src="/viewer/inspect.js"></script>"#;
impl Page<'_> {
    pub(in crate::http::web) fn inspector(
        &self,
        title: &str,
        url: &str,
        id: Option<u64>,
    ) -> String {
        let id = id
            .map(|i| format!(r#" data-object="{i}""#))
            .unwrap_or_default();
        format!(
            r#"<details hidden class="sky-mesh"{id} data-mesh="{}"><summary>{} · <bdi>{}</bdi></summary>
 <p>{}</p><small hidden>{}</small><canvas hidden tabindex="0" aria-label="{}"></canvas><button type="button" hidden>{}</button></details>"#,
            esc(url),
            self.t("mesh.title"),
            esc(title),
            self.t("mesh.note"),
            self.t("sky.unavailable"),
            esc(title),
            self.t("fleet.reset")
        )
    }
    pub(in crate::http::web) fn suggestions(
        &self,
        db: &Connection,
        ids: impl Iterator<Item = u64>,
    ) -> Api<String> {
        self.suggest_with(db, ids, |p| available(p, false, true))
    }
    pub(super) fn suggest_with(
        &self,
        db: &Connection,
        ids: impl Iterator<Item = u64>,
        asset: impl Fn(&str) -> Option<String>,
    ) -> Api<String> {
        if !db.table_exists(None, "ct_satcat")? || !db.table_exists(None, "model_asset")? {
            return Ok(String::new());
        }
        let Ok(mut q)=db.prepare("SELECT name,local_path FROM model_asset WHERE source='nasa-github' AND size_bytes BETWEEN 1 AND 4194304 AND local_path IS NOT NULL AND length(name) BETWEEN 3 AND 256 LIMIT 513") else{return Ok(String::new())};
        let mut rows = q.query([])?;
        let mut local = Vec::new();
        while let Some(row) = rows.next()? {
            if local.len() >= 512 {
                return Ok(String::new());
            }
            let path: String = row.get(1)?;
            if path.ends_with(".glb")
                && let Some(url) = asset(&path)
            {
                local.push((row.get::<_, String>(0)?, url));
            }
        }
        if local.is_empty() {
            return Ok(String::new());
        }
        let allowed = ids.collect::<HashSet<_>>();
        let mut index = HashMap::new();
        for (i, (title, _)) in local.iter().enumerate() {
            let words = title
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>();
            let initials = words
                .iter()
                .filter_map(|w| w.chars().next())
                .collect::<String>()
                .to_ascii_uppercase();
            let full = words.concat().to_ascii_uppercase();
            for key in [
                Some(full),
                ((3..=6).contains(&initials.len()) && words.iter().all(|w| w.len() > 1))
                    .then_some(initials),
            ]
            .into_iter()
            .flatten()
            {
                if key.len() >= 3 {
                    index
                        .entry(key)
                        .and_modify(|entry: &mut Option<usize>| {
                            if *entry != Some(i) {
                                *entry = None
                            }
                        })
                        .or_insert(Some(i));
                }
            }
        }
        let Ok(mut names)=db.prepare("SELECT norad,name FROM ct_satcat WHERE norad BETWEEN 1 AND 999999999 AND decay IS NULL AND length(name) BETWEEN 3 AND 256 AND kind IN ('PAYLOAD','PAY','PL')")else{return Ok(String::new())};
        let mut rows = names.query([])?;
        let mut found = vec![Vec::new(); local.len()];
        while let Some(row) = rows.next()? {
            let raw: String = row.get(1)?;
            if !raw.is_ascii() {
                continue;
            }
            let key = raw
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_uppercase();
            if let Some(Some(i)) = index.get(&key)
                && found[*i].len() < 2
            {
                found[*i].push(u64::from(row.get::<_, u32>(0)?))
            }
        }
        let mut out = String::new();
        for (ids, (title, url)) in found.iter().zip(local) {
            if let [id] = ids.as_slice()
                && allowed.contains(id)
            {
                out += &self.inspector(&title, &url, Some(*id));
                if out.len() > 64 * 1024 {
                    return Ok(String::new());
                }
            }
        }
        Ok(out)
    }
}
