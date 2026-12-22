use super::*;

fn mailbox(raw: &str) -> Option<&str> {
    let value = raw.trim();
    let (local, domain) = value.split_once('@')?;
    let valid = !local.is_empty()
        && local.len() <= 64
        && value.len() <= 254
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
        && domain.contains('.')
        && domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        });
    valid.then_some(value)
}
impl Page<'_> {
    pub(super) fn feedback(&self) -> String {
        self.report(&std::env::var("SPACE_SAFETY_CONTACT_EMAIL").unwrap_or_default())
    }
    fn report(&self, raw: &str) -> String {
        let contact = mailbox(raw).map_or_else(
            || self.t("feedback.none"),
            |address| format!(r#"<a dir="ltr" href="mailto:{address}">{address}</a>"#),
        );
        format!(
            r#"<section class="sky-wrap sky-account"><div class="sky-toolbar"><h1>{}</h1><a href="/docs">{}</a></div>
        <article class="sky-item"><p>{contact}</p><p>{}</p><p>{}</p></article></section>"#,
            self.t("feedback.title"),
            self.t("docs.title"),
            self.t("feedback.include"),
            self.t("feedback.redact")
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_is_single_and_optional() {
        let args = Words::new();
        let p = Page::parse("/feedback", &args, "").unwrap();
        for raw in [
            "",
            "a@b",
            "x@a..net",
            "a@-test.net",
            "x@example.org?bcc=v",
            "x%0a@example.org",
            "x@example.org\r\nBcc: y",
            "a@b.org,c@d.org",
            "<script>",
        ] {
            assert!(!p.report(raw).contains("mailto:"));
        }
        assert!(
            p.report(" support+leo@example.org ")
                .contains("mailto:support+leo@example.org")
        );
        for lang in LANGS.keys() {
            let args = Words::from([("lang".into(), lang.clone())]);
            let p = Page::parse("/feedback", &args, "").unwrap();
            assert!(p.report("").contains(&p.t("feedback.none")));
        }
        for path in ["/keys", "/users", "/feedback"] {
            assert_eq!(
                route(&Method::GET, &path.parse().unwrap(), "")
                    .unwrap()
                    .status(),
                if path == "/feedback" { 200 } else { 404 }
            );
        }
    }
}
