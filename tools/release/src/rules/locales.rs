use super::*;

pub(super) const LANGS: [&str; 22] = [
    "zh-CN", "zh-TW", "en", "ja", "ko", "es", "pt", "fr", "de", "it", "ru", "ar", "hi", "id", "vi",
    "th", "tr", "nl", "pl", "fa", "uk", "he",
];
static DIRECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bt\(\s*"([A-Za-z0-9_.-]+)""#).unwrap());
pub(super) struct Catalog {
    pub keys: BTreeSet<String>,
    pub used: BTreeSet<String>,
}
impl Catalog {
    pub fn load(raw: &str) -> Result<Self> {
        let mut words: BTreeMap<String, BTreeMap<String, String>> = serde_json::from_str(raw)?;
        let english = words.get("en").ok_or("missing en")?;
        if english.is_empty() || words.len() != LANGS.len() {
            return Err("invalid web locale inventory".into());
        }
        let keys: BTreeSet<_> = english.keys().cloned().collect();
        for lang in LANGS {
            let values = words
                .remove(lang)
                .ok_or_else(|| format!("missing locale {lang}"))?;
            if let Some(key) = values
                .iter()
                .find_map(|(k, v)| v.trim().is_empty().then_some(k))
            {
                return Err(format!("empty translation {lang}/{key}").into());
            }
            if values.keys().ne(keys.iter()) {
                let others: BTreeSet<_> = values.into_keys().collect();
                return Err(format!(
                    "locale {lang} differs at {:?}",
                    keys.symmetric_difference(&others).next()
                )
                .into());
            }
        }
        Ok(Self {
            keys,
            used: BTreeSet::new(),
        })
    }
    pub fn references(&mut self, path: &str, text: &str) -> Result<()> {
        if path.starts_with("app/src/http/web/") && path.ends_with(".rs") {
            for cap in DIRECT.captures_iter(text) {
                let key = &cap[1];
                if !self.keys.contains(key) {
                    return Err(format!("undefined translation {key} in {path}").into());
                }
                self.used.insert(key.to_owned());
            }
        }
        Ok(())
    }
}
